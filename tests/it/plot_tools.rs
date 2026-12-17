//! Plot1D/Plot2D own their tools, as silx's `PlotWindow` does: a toolbar button
//! opens the tool in silx's slot.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileData, ProfileRoiKind};
use rsplot::{
    Plot2D, ProfileMethod, ProfileMode, ScatterToolChange, ScatterVisualizationToolButton,
};
use std::cell::RefCell;
use std::rc::Rc;

fn plot2d_harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 130.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut p = pc.borrow_mut();
            p.show_with_toolbar(ui);
        });
    (p, h)
}

#[test]
fn plot2d_colormap_button_toggles_its_own_dialog() {
    let (p, mut h) = plot2d_harness();
    h.run();
    assert!(!p.borrow().colormap_dialog_open());
    h.get_by_label("Change colormap").click();
    h.run();
    assert!(p.borrow().colormap_dialog_open());
    // The open dialog covers the toolbar in this single-viewport harness, so
    // press the button by keyboard.
    h.get_by_label("Change colormap").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(!p.borrow().colormap_dialog_open());
}

#[test]
fn plot2d_colormap_dialog_can_be_opened_by_api() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    assert!(p.borrow().colormap_dialog_open());
}

#[test]
fn plot2d_mask_button_toggles_its_own_tools() {
    let (p, mut h) = plot2d_harness();
    h.run();
    assert!(!p.borrow().mask_tools_open());
    h.get_by_label("Display/hide mask tools").click();
    h.run();
    assert!(p.borrow().mask_tools_open());
    h.get_by_label("Display/hide mask tools").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(!p.borrow().mask_tools_open());
}

#[test]
fn plot2d_mask_follows_the_active_image_shape() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    assert_eq!((p.borrow().mask().width, p.borrow().mask().height), (4, 3));
}

#[test]
fn plot2d_profile_button_and_menu_select_the_mode() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Define a line profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Line);
    // The button toggles the tool off, and back on to the chosen mode.
    h.get_by_label("Profile tool").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    h.get_by_label("Profile tool").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Line);
}

#[test]
fn plot2d_profile_editor_sets_the_profile_method() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 2.0),
        },
    );
    h.run();
    assert_eq!(p.borrow().profile_params().method, ProfileMethod::Mean);
    // The profile window opens over the toolbar in this single-viewport
    // harness, so press the buttons by keyboard.
    h.get_by_label("Compute profile mean").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    h.get_by_label("Compute profile sum").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(p.borrow().profile_params().method, ProfileMethod::Sum);
}

/// silx `setRoiData` writes the width the spin box shows with a method pick:
/// a width set from code beyond its 1..1000 range comes back limited to it.
#[test]
fn plot2d_profile_editor_writes_the_shown_width_with_the_method() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    {
        let mut p = p.borrow_mut();
        let manager = p.profile_manager_mut();
        let id = manager.add_interactive_roi(
            ManagedKind::Roi(ProfileRoiKind::ImageLine),
            ManagedGeometry::Segment {
                start: (0.0, 0.0),
                end: (3.0, 2.0),
            },
        );
        manager.set_line_width(id, 1500);
    }
    h.run();
    assert_eq!(p.borrow().profile_params().line_width, 1500);
    h.get_by_label("Compute profile mean").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    h.get_by_label("Compute profile sum").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    let params = p.borrow().profile_params();
    assert_eq!(
        (params.line_width, params.method),
        (1000, ProfileMethod::Sum)
    );
}

/// A `QMenu` closes on a triggered action, not on its slider widget actions
/// (silx PlotToolButtons.py:687-702).
#[test]
fn the_scatter_visualization_sliders_leave_the_menu_open() {
    let mut button = ScatterVisualizationToolButton::new();
    let changes = RefCell::new(Vec::new());
    let mut h = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 600.0))
        .build_ui(|ui| changes.borrow_mut().extend(button.ui(ui)));
    h.get_by_label(ScatterVisualizationToolButton::TOOLTIP)
        .click();
    h.run();
    for path in [&["Binned Statistic", "N Bins"][..], &["Symbol Size"]] {
        for entry in path {
            h.get_by_label_contains(entry).click();
            h.run();
        }
        let reported = changes.borrow().len();
        h.get_by_role(egui::accesskit::Role::Slider).click();
        h.run();
        assert_eq!(changes.borrow().len(), reported + 1, "{path:?}");
        assert!(
            h.query_by_role(egui::accesskit::Role::Slider).is_some(),
            "{path:?}"
        );
    }
    h.get_by_label_contains("Binned Statistic").click();
    h.run();
    h.get_by_label("Count").click();
    h.run();
    assert!(h.query_by_label("Points").is_none());
}

/// silx adds untracked `QSlider`s (PlotToolButtons.py:560-572, 687-692):
/// the groove pages ten steps from the value rather than jumping to the
/// pointer.
#[test]
fn the_scatter_visualization_slider_grooves_page() {
    let mut button = ScatterVisualizationToolButton::new();
    let changes = RefCell::new(Vec::new());
    let mut h = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 600.0))
        .build_ui(|ui| changes.borrow_mut().extend(button.ui(ui)));
    h.get_by_label(ScatterVisualizationToolButton::TOOLTIP)
        .click();
    h.run();
    for (path, change) in [
        (
            &["Binned Statistic", "N Bins"][..],
            ScatterToolChange::Bins(110),
        ),
        (&["Symbol Size"], ScatterToolChange::Size(16.0)),
    ] {
        for entry in path {
            h.get_by_label_contains(entry).click();
            h.run();
        }
        changes.borrow_mut().clear();
        let rect = h.get_by_role(egui::accesskit::Role::Slider).rect();
        let pos = egui::pos2(rect.right() - 2.0, rect.center().y);
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            // Held no longer than the 500 ms before the page repeats.
            h.run_steps(1);
        }
        h.run();
        assert_eq!(changes.borrow().as_slice(), [change], "{path:?}");
    }
}

/// silx's slider has `setTracking(False)` (PlotToolButtons.py:568): the items
/// are resized on release, not during the drag.
#[test]
fn the_toolbar_symbol_size_applies_on_release() {
    let (p, _) = plot2d_harness();
    let curve = p.borrow_mut().add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| pc.borrow_mut().symbol_tool_button(ui));
    h.get_by_label("Symbol").click();
    h.run();
    let size = || p.borrow().curve_data(curve).map(|c| c.marker_size);
    let before = size();
    let track = h.get_by_role(egui::accesskit::Role::Slider).rect();
    // The handle (15 px) of size 6 on silx's 1..=20 slider.
    let handle = track.left_center() + egui::vec2(7.5 + 5.0 / 19.0 * (track.width() - 15.0), 0.0);
    let end = track.right_center() - egui::vec2(1.0, 0.0);
    h.hover_at(handle);
    h.drag_at(handle);
    h.step();
    h.hover_at(end);
    h.step();
    assert_eq!(size(), before, "applied during the drag");
    h.drop_at(end);
    h.run();
    assert_eq!(size(), Some(20.0));
}

/// silx's scale actions are not checkable (PlotToolButtons.py:270-285): the
/// menu marks none of them, for either axis.
#[test]
fn plot1d_scale_menus_mark_no_entry() {
    for axis in ["X", "Y"] {
        let (_, mut h) = plot1d_harness();
        h.run();
        h.get_by_label(&format!("{axis}-axis scale is linear"))
            .click();
        h.run();
        for name in ["Linear", "Logarithmic", "Arcsinh"] {
            let label = format!("{name} {axis}-axis");
            let node = h.get_by_label(&label);
            assert_eq!(node.accesskit_node().toggled(), None, "{label}");
        }
    }
}

/// silx's standalone `CurveToolBar` holds the checkable log actions
/// (tools/toolbars.py:205-213), whatever window the plot belongs to; the
/// scale buttons are `Plot1D`'s own toolbar's.
#[test]
fn curve_toolbar_on_a_plot1d_holds_the_log_actions() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(rsplot::Plot1D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let p = plot.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            rsplot::CurveToolBar::new().ui(ui, &mut p.borrow_mut());
        });
    h.run();
    h.get_by_label("Logarithmic x-axis when checked").click();
    h.run();
    assert!(plot.borrow().is_x_logarithmic());
    h.get_by_label("Logarithmic y-axis when checked");
}

#[test]
fn plot2d_profile_menu_offers_the_cross() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Define a cross profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Cross);
}

#[test]
fn plot2d_directed_line_profile_keeps_the_drawn_direction() {
    let (p, mut h) = plot2d_harness();
    let ramp: Vec<f32> = (0..16).map(|i| (i % 4) as f32).collect();
    p.borrow_mut().try_add_default_image(4, 4, &ramp).unwrap();
    h.run();
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Define a directed line profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::DirectedLine);
    let first_profile = |h: &mut Harness<'static>, kind: ProfileRoiKind| -> Vec<f64> {
        let id = p.borrow_mut().profile_manager_mut().add_roi(
            ManagedKind::Roi(kind),
            ManagedGeometry::Segment {
                start: (3.0, 3.0),
                end: (0.0, 0.0),
            },
        );
        h.run();
        match p.borrow().profile_manager().profile(id) {
            Some(ProfileData::Curve(c)) => c
                .profile
                .iter()
                .copied()
                .filter(|v| v.is_finite())
                .collect(),
            other => panic!("no curve profile: {other:?}"),
        }
    };
    let y = first_profile(&mut h, ProfileRoiKind::ImageDirectedLine);
    assert!(y.first() > y.last(), "{y:?}");
    // The plain line orders its endpoints left to right.
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    let y = first_profile(&mut h, ProfileRoiKind::ImageLine);
    assert!(y.first() < y.last(), "{y:?}");
}

#[test]
fn plot2d_clear_profile_button_drops_the_profile_and_the_mode() {
    let (p, mut h) = plot2d_harness();
    let ramp: Vec<f32> = (0..16).map(|i| (i % 4) as f32).collect();
    p.borrow_mut().try_add_default_image(4, 4, &ramp).unwrap();
    h.run();
    // Nothing to clear yet: the button is disabled (silx `_ClearAction`).
    // kittest exposes the disabled flag only through its Debug output.
    assert!(format!("{:?}", h.get_by_label("Clear the profiles")).contains("disabled: true"));
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    h.run();
    assert_eq!(p.borrow().profile_windows().rois().len(), 1);
    // The profile window opens over the toolbar in this single-viewport
    // harness, so press the button by keyboard.
    h.get_by_label("Clear the profiles").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    assert!(p.borrow().profile_manager().rois().is_empty());
    assert!(p.borrow().profile_windows().rois().is_empty());
}

fn plot1d_harness() -> (Rc<RefCell<rsplot::Plot1D>>, Harness<'static>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(rsplot::Plot1D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 600.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut p = pc.borrow_mut();
            p.show_with_toolbar(ui);
        });
    (p, h)
}

#[test]
fn plot1d_roi_button_opens_the_curve_roi_table() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| v * 2.0).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &y, egui::Color32::BLUE, "c");
        p.set_active_curve(Some(curve));
    }
    p.borrow_mut()
        .add_managed_roi(rsplot::ManagedRoi::new(rsplot::Roi::VRange {
            x: (2.0, 5.0),
        }));
    h.run();
    assert!(!p.borrow().curves_roi_open());
    assert!(h.query_by_label("Raw Counts").is_none());
    h.get_by_label("Regions Of Interest").click();
    h.run();
    assert!(p.borrow().curves_roi_open());
    assert!(h.query_by_label("Raw Counts").is_some());
    assert_eq!(p.borrow().curves_roi_widget().rows().len(), 1);
}

#[test]
fn plot1d_fit_button_opens_the_fit_on_the_active_curve_and_overlays_the_result() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..=100).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| 0.01 * v * v + 2.0 * v + 1.0).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &y, egui::Color32::BLUE, "line");
        p.set_active_item(Some(curve));
        p.set_graph_x_limits(20.0, 40.0);
    }
    h.run();
    assert!(!p.borrow().fit_open());
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert!(p.borrow().fit_open());
    // silx FitAction: the fit range follows the visible X window.
    let limits = p.borrow().x_limits();
    assert_eq!(p.borrow().fit_widget().fit_range(), Some(limits));
    // A finished fit overlays `Fit <legend>` on the plot (FitAction.handle_signal).
    p.borrow_mut()
        .fit_widget_mut()
        .set_selected_choice(rsplot::FitModelChoice::Polynomial2);
    p.borrow_mut().fit_widget_mut().estimate();
    p.borrow_mut().fit_widget_mut().start_fit();
    h.run();
    assert!(p.borrow().curve_by_legend("Fit <line>").is_some());
}

/// silx `Plot1D` turns `setXRangeUpdatedOnZoom` and
/// `setFittedItemUpdatedFromActiveCurve` on (PlotWindow.py:981-984): the open
/// fit follows the zoom and the active curve until they are turned off.
#[test]
fn plot1d_fit_follows_zoom_and_active_curve_until_disabled() {
    let (p, mut h) = plot1d_harness();
    assert!(p.borrow().is_x_range_updated_on_zoom());
    assert!(p.borrow().is_fitted_item_updated_from_active_curve());
    let x: Vec<f64> = (0..=100).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| 2.0 * v + 1.0).collect();
    let (a, b) = {
        let mut p = p.borrow_mut();
        let a = p.add_curve_with_legend(&x, &y, egui::Color32::BLUE, "a");
        let b = p.add_curve_with_legend(&x, &y, egui::Color32::RED, "b");
        p.set_active_item(Some(a));
        p.set_graph_x_limits(20.0, 40.0);
        (a, b)
    };
    h.run();
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert_eq!(p.borrow().fit_widget().fit_range(), Some((20.0, 40.0)));
    assert_eq!(p.borrow().fit_target(), Some(a));

    p.borrow_mut().set_graph_x_limits(50.0, 60.0);
    p.borrow_mut().set_active_item(Some(b));
    h.run();
    assert_eq!(p.borrow().fit_widget().fit_range(), Some((50.0, 60.0)));
    assert_eq!(p.borrow().fit_target(), Some(b));

    p.borrow_mut().set_x_range_updated_on_zoom(false);
    p.borrow_mut()
        .set_fitted_item_updated_from_active_curve(false);
    p.borrow_mut().set_graph_x_limits(70.0, 80.0);
    p.borrow_mut().set_active_item(Some(a));
    h.run();
    assert_eq!(p.borrow().fit_widget().fit_range(), Some((50.0, 60.0)));
    // silx drops the item when the following stops (fit.py:392-401).
    assert_eq!(p.borrow().fit_target(), None);
}

fn roi_names(p: &Rc<RefCell<rsplot::Plot1D>>) -> Vec<String> {
    p.borrow()
        .curves_roi_widget()
        .rows()
        .iter()
        .map(|r| r.label.clone())
        .collect()
}

/// silx `CurvesROIWidget` buttons: Add ROI / Delete ROI / Reset, and the INI
/// file written by Save is read back by Load.
#[test]
fn plot1d_roi_window_buttons_add_delete_reset_save_load() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| v * 2.0).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &y, egui::Color32::BLUE, "c");
        p.set_active_item(Some(curve));
        p.set_curves_roi_open(true);
    }
    h.run();
    // Showing the empty table adds the default ROI, spanning all the curves
    // (silx `_add`).
    assert_eq!(roi_names(&p), ["ICR"]);
    assert_eq!(p.borrow().curves_roi_widget().rows()[0].from, 0.0);
    assert_eq!(p.borrow().curves_roi_widget().rows()[0].to, 9.0);
    h.get_by_label("Add ROI").click();
    h.run();
    assert_eq!(roi_names(&p), ["ICR", "newroi 1"]);
    // Delete removes the selected row; a new ROI is the selected one (silx
    // `ROITable.addRoi`), and with none selected it does nothing.
    h.get_by_label("ICR").click();
    h.run();
    h.get_by_label("Delete ROI").click();
    h.run();
    assert_eq!(roi_names(&p), ["newroi 1"]);
    h.get_by_label("Delete ROI").click();
    h.run();
    assert_eq!(roi_names(&p), ["newroi 1"]);
    h.get_by_label("Add ROI").click();
    h.run();
    h.get_by_label("newroi 1").click();
    h.run();
    h.get_by_label("Delete ROI").click();
    h.run();
    assert_eq!(roi_names(&p), ["newroi 2"]);
    p.borrow_mut().reset_curves_rois();
    h.run();
    assert_eq!(roi_names(&p), ["ICR"]);

    let path = std::env::temp_dir().join(format!("rsplot_rois_{}.ini", std::process::id()));
    p.borrow().save_curves_rois(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[ROI.roidict.ICR]\ntype = Default\nname = ICR\nfrom = 0.0\nto = 9.0"));
    h.get_by_label("Add ROI").click();
    h.run();
    assert_eq!(roi_names(&p).len(), 2);
    p.borrow_mut().load_curves_rois(&path).unwrap();
    h.run();
    assert_eq!(roi_names(&p), ["ICR"]);
    std::fs::remove_file(&path).ok();

    // Reset leaves only the default ROI.
    h.get_by_label("Add ROI").click();
    h.run();
    h.get_by_label("Reset").click();
    h.run();
    assert_eq!(roi_names(&p), ["ICR"]);
}

/// silx `_FitItemSelector`, which a `Plot1D` fit uses by default: with several
/// curves and none active the fit opens on no curve, with no picker, and takes
/// the curve made active.
#[test]
fn plot1d_fit_opens_without_a_picker_when_the_item_is_ambiguous() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    let b = {
        let mut p = p.borrow_mut();
        p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "a");
        let b = p.add_curve_with_legend(&x, &x, egui::Color32::RED, "b");
        p.set_active_item(None);
        b
    };
    h.run();
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert!(p.borrow().fit_open() && !p.borrow().fit_picker_open());
    assert_eq!(p.borrow().fit_target(), None);

    p.borrow_mut().set_active_item(Some(b));
    h.run();
    assert_eq!(p.borrow().fit_target(), Some(b));
}

/// silx `FitAction._initFit`, run when the fit does not follow the plot: with
/// several curves and none active it asks which one to fit; Cancel leaves the fit closed, OK fits the chosen curve.
#[test]
fn plot1d_fit_asks_which_curve_when_several_and_none_active() {
    let (p, mut h) = plot1d_harness();
    p.borrow_mut()
        .set_fitted_item_updated_from_active_curve(false);
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    let (a, b) = {
        let mut p = p.borrow_mut();
        let a = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "a");
        let b = p.add_curve_with_legend(&x, &x, egui::Color32::RED, "b");
        p.set_active_item(None);
        (a, b)
    };
    h.run();
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert!(!p.borrow().fit_open());
    assert!(p.borrow().fit_picker_open());
    p.borrow_mut().cancel_fit_picker();
    assert!(!p.borrow().fit_picker_open() && !p.borrow().fit_open());

    h.get_by_label("Open a fit dialog").click();
    h.run();
    {
        let mut p = p.borrow_mut();
        let dialog = p.fit_picker_mut().unwrap();
        let index = dialog.items().iter().position(|i| i.label == "b").unwrap();
        dialog.set_selected(index, true);
        p.accept_fit_picker();
    }
    h.run();
    assert!(p.borrow().fit_open() && !p.borrow().fit_picker_open());
    assert_eq!(p.borrow().fit_target(), Some(b));
    let _ = a;
}

/// silx runs the picker with `exec` (actions/fit.py:243): the plot's own
/// buttons take no click until it is closed.
#[test]
fn plot1d_fit_picker_is_modal() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        p.set_fitted_item_updated_from_active_curve(false);
        p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "a");
        p.add_curve_with_legend(&x, &x, egui::Color32::RED, "b");
        p.set_active_item(None);
    }
    h.run();
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert!(p.borrow().fit_picker_open());

    h.get_by_label("Regions Of Interest").click();
    h.run();
    assert!(!p.borrow().curves_roi_open());

    h.get_by_label("Cancel").click();
    h.run();
    assert!(!p.borrow().fit_picker_open());
    h.get_by_label("Regions Of Interest").click();
    h.run();
    assert!(p.borrow().curves_roi_open());
}

/// A `QDialog`: Escape rejects it and Enter presses its default button, OK.
#[test]
fn plot1d_fit_picker_takes_the_dialog_keys() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        p.set_fitted_item_updated_from_active_curve(false);
        p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "a");
        p.add_curve_with_legend(&x, &x, egui::Color32::RED, "b");
        p.set_active_item(None);
    }
    h.run();
    for (key, fits) in [(egui::Key::Escape, false), (egui::Key::Enter, true)] {
        h.get_by_label("Open a fit dialog").click();
        h.run();
        p.borrow_mut()
            .fit_picker_mut()
            .expect("a picker")
            .set_selected(1, true);
        h.run();
        h.key_press(key);
        h.run();
        assert!(!p.borrow().fit_picker_open(), "{key:?}");
        assert_eq!(p.borrow().fit_open(), fits, "{key:?}");
    }
}

/// silx `_getUniqueCurveOrHistogram` counts only visible items: with one of two
/// curves hidden the visible one is fitted directly, with no picker.
#[test]
fn plot1d_fit_ignores_hidden_curves_when_choosing_the_item() {
    let (p, mut h) = plot1d_harness();
    p.borrow_mut()
        .set_fitted_item_updated_from_active_curve(false);
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    let visible = {
        let mut p = p.borrow_mut();
        let a = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "a");
        let b = p.add_curve_with_legend(&x, &x, egui::Color32::RED, "b");
        p.set_active_item(None);
        p.set_item_visible(a, false);
        b
    };
    h.run();
    h.get_by_label("Open a fit dialog").click();
    h.run();
    assert!(!p.borrow().fit_picker_open());
    assert!(p.borrow().fit_open());
    assert_eq!(p.borrow().fit_target(), Some(visible));
}

#[test]
fn plot2d_profile_drag_adds_one_roi_and_replaces_it_when_drawn_again() {
    use rsplot::YAxis;
    let (p, mut h) = plot2d_harness();
    let ramp: Vec<f32> = (0..16).map(|i| (i % 4) as f32).collect();
    p.borrow_mut().try_add_default_image(4, 4, &ramp).unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    h.run();
    h.run();
    let drag = |h: &mut Harness<'static>, x: f64, y: f64| {
        let a = p.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
        let b = p.borrow().data_to_pixel(x + 0.5, y, YAxis::Left).unwrap();
        h.hover_at(a);
        h.step();
        h.drag_at(a);
        h.step();
        for t in [0.2f32, 0.5, 0.8, 1.0] {
            h.hover_at(a + (b - a) * t);
            h.step();
        }
        h.drop_at(b);
        h.step();
        h.step();
    };
    drag(&mut h, 0.2, 1.5);
    let rois = p.borrow().profile_manager().rois();
    assert_eq!(rois.len(), 1);
    assert_eq!(p.borrow().profile_windows().rois(), rois);
    // The popup window opened by the first drag covers the left of the plot.
    p.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    h.step();
    drag(&mut h, 3.0, 2.5);
    // silx single-profile mode (tools/profile/manager.py:764-766).
    let first = rois;
    let rois = p.borrow().profile_manager().rois();
    assert_eq!(rois.len(), 1);
    assert_ne!(rois, first);
    let Some(rsplot::widget::profile_manager::ManagedGeometry::Position(y)) =
        p.borrow().profile_manager().geometry(rois[0])
    else {
        panic!("a horizontal profile sits at a position");
    };
    assert!((2.0..3.0).contains(&y), "{y}");
}

#[test]
fn colormap_dialog_gamma_box_is_disabled_unless_the_normalization_is_gamma() {
    use rsplot::Normalization;
    let (p, mut h) = plot2d_harness();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let disabled_boxes = |h: &Harness<'_>| {
        h.query_all_by_role(egui::accesskit::Role::SpinButton)
            .filter(|n| n.accesskit_node().is_disabled())
            .count()
    };
    assert!(h.query_by_label("Gamma:").is_some(), "always listed");
    let linear = disabled_boxes(&h);

    p.borrow_mut().colormap_dialog_mut().normalization = Normalization::Gamma;
    h.run();
    assert!(h.query_by_label("Gamma:").is_some());
    assert_eq!(disabled_boxes(&h) + 1, linear, "the gamma box is enabled");
}

/// silx `MaskToolsWidget.__imageUpdated`: the panel is enabled only for a
/// visible, non-empty active image, and its threshold group only for 2D data.
#[test]
fn plot2d_mask_panel_enable_state_follows_the_active_image() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut().set_mask_tools_open(true);
    h.run();
    assert!(!p.borrow().mask().is_enabled(), "no image");

    let img = p
        .borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    h.run();
    assert!(p.borrow().mask().is_enabled(), "visible image");
    assert!(!h.get_by_label("Mask below").accesskit_node().is_disabled());

    p.borrow_mut().set_item_visible(img, false);
    h.run();
    assert!(!p.borrow().mask().is_enabled(), "hidden image");

    p.borrow_mut().set_item_visible(img, true);
    let rgba = p.borrow_mut().add_rgba_image(2, 2, &[[255, 0, 0, 255]; 4]);
    assert!(p.borrow_mut().set_active_image(Some(rgba)));
    h.run();
    h.run();
    assert!(p.borrow().mask().is_enabled(), "rgba image");
    assert!(
        h.get_by_label("Mask below").accesskit_node().is_disabled(),
        "no threshold for 3D data"
    );
}

/// silx `_initThresholdGroupBox`: Below / Between / Above buttons, the Min and
/// Max fields of the chosen mode, and an apply button named after it.
#[test]
fn plot2d_mask_threshold_group_has_mode_buttons() {
    let (p, mut h) = plot2d_harness();
    h.set_size(egui::vec2(1400.0, 800.0));
    p.borrow_mut().set_mask_tools_open(true);
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    h.run();
    for b in [
        rsplot::ThresholdMode::Below.tooltip(),
        rsplot::ThresholdMode::Between.tooltip(),
        rsplot::ThresholdMode::Above.tooltip(),
        "Mask below",
        "Min:",
    ] {
        assert!(h.query_by_label(b).is_some(), "{b}");
    }
    assert!(h.query_by_label("Max:").is_none());
    h.get_by_label(rsplot::ThresholdMode::Between.tooltip())
        .click();
    h.run();
    h.run();

    assert!(h.query_by_label("Mask between").is_some());
    assert!(h.query_by_label("Max:").is_some());
    h.get_by_label(rsplot::ThresholdMode::Above.tooltip())
        .click();
    h.run();
    h.run();
    assert!(h.query_by_label("Mask above").is_some());
    assert!(h.query_by_label("Min:").is_none());
}

/// silx `ROITable._updateRoiInfo` with no active curve keeps the ROI rows and
/// shows `????????` for counts and areas.
#[test]
fn plot1d_roi_table_keeps_its_rows_without_an_active_curve() {
    use rsplot::CurvesRoiColumn as C;
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "c");
        p.set_active_item(Some(curve));
        p.add_curves_roi();
        p.set_curves_roi_open(true);
    }
    h.run();
    p.borrow_mut().set_active_item(None);
    h.run();
    let p = p.borrow();
    let w = p.curves_roi_widget();
    assert_eq!(w.rows().len(), 1);
    let row = w.rows()[0].clone();
    assert_eq!(w.cell_text(&row, C::RawCounts), "????????");
    assert_eq!(w.cell_text(&row, C::From), "0.0");
}

/// silx `CurvesROIWidget._add`: the ICR ROI is of type `Default`, the others
/// take the X axis label; the Type column shows it.
#[test]
fn plot1d_roi_table_shows_the_roi_type() {
    use rsplot::CurvesRoiColumn as C;
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        p.set_graph_x_label("Energy");
        let curve = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "c");
        p.set_active_item(Some(curve));
        p.add_curves_roi();
        p.add_curves_roi();
        p.set_curves_roi_open(true);
    }
    h.run();
    let p = p.borrow();
    let w = p.curves_roi_widget();
    let rows = w.rows().to_vec();
    assert_eq!(w.cell_text(&rows[0], C::Type), "Default");
    assert_eq!(w.cell_text(&rows[1], C::Type), "Energy");
}

/// silx `ROITable._updateRoiInfo`: the ICR ROI follows the X range of the
/// active curve, not of all the curves.
#[test]
fn plot1d_icr_roi_follows_the_active_curve() {
    let (p, mut h) = plot1d_harness();
    let xa: Vec<f64> = (0..10).map(f64::from).collect();
    let xb: Vec<f64> = (0..=100).map(f64::from).collect();
    let b = {
        let mut p = p.borrow_mut();
        let a = p.add_curve_with_legend(&xa, &xa, egui::Color32::BLUE, "a");
        let b = p.add_curve_with_legend(&xb, &xb, egui::Color32::RED, "b");
        p.set_active_item(Some(a));
        p.add_curves_roi();
        p.set_curves_roi_open(true);
        b
    };
    h.run();
    let span = |p: &Rc<RefCell<rsplot::Plot1D>>| {
        let w = p.borrow();
        let r = &w.curves_roi_widget().rows()[0];
        (r.from, r.to)
    };
    assert_eq!(span(&p), (0.0, 9.0));
    p.borrow_mut().set_active_item(Some(b));
    h.run();
    assert_eq!(span(&p), (0.0, 100.0));
}

/// silx `_RoiMarkerHandler`: only the selected ROI shows its markers (all of
/// them with "show all ROI"); the ICR markers are black and not draggable,
/// the others blue.
#[test]
fn plot1d_roi_markers_follow_the_selection_and_the_icr_rules() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "c");
        p.set_active_item(Some(curve));
        p.add_curves_roi();
        p.add_curves_roi();
        p.set_curves_roi_open(true);
    }
    h.run();
    let visible = |p: &Rc<RefCell<rsplot::Plot1D>>| -> Vec<bool> {
        let p = p.borrow();
        (0..2)
            .map(|i| p.is_item_visible(p.curves_roi_markers(i).unwrap().min))
            .collect()
    };
    // A new ROI becomes the selected one.
    assert_eq!(visible(&p), [false, true]);
    {
        let p = p.borrow();
        let marker = |i| {
            p.marker(p.curves_roi_markers(i).unwrap().min)
                .unwrap()
                .clone()
        };
        assert!(!marker(0).is_draggable);
        assert!(marker(1).is_draggable);
        assert_eq!(marker(0).color, rsplot::ItemColor::UNSET);
        assert_eq!(marker(1).color, egui::Color32::BLUE.into());
    }
    h.get_by_label("ICR").click();
    h.run();
    assert_eq!(visible(&p), [true, false]);
    h.get_by_label("show all ROI").click();
    h.run();
    assert_eq!(visible(&p), [true, true]);
}

/// silx `CurvesROIWidget` adds the default ICR ROI when it is shown with an
/// empty table; the toolbar button opens it the same way.
#[test]
fn plot1d_roi_window_adds_the_icr_roi_when_shown_empty() {
    let (p, mut h) = plot1d_harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &x, egui::Color32::BLUE, "c");
        p.set_active_item(Some(curve));
    }
    h.run();
    h.get_by_label("Regions Of Interest").click();
    h.run();
    assert_eq!(roi_names(&p), ["ICR"]);
    p.borrow_mut().set_curves_roi_open(false);
    p.borrow_mut().set_curves_roi_open(true);
    h.run();
    assert_eq!(roi_names(&p), ["ICR"], "a non-empty table is left alone");
}

// silx draws every ROI of the profile manager on the plot, not only the one the
// drag positions: a line added through the manager shows in its colour.
#[test]
fn a_manager_profile_line_is_drawn_on_the_image() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    let data: Vec<f32> = (0..96 * 128).map(|i| (i % 128) as f32 / 127.0).collect();
    p.borrow_mut()
        .try_add_default_image(128, 96, &data)
        .unwrap();
    h.run();
    // Magenta pixels on the data row 48 in the strip of the image right of the
    // floating profile window (x >= 665).
    let (y, _x0, x1) = {
        let p = p.borrow();
        let a = p.data_to_pixel(2.0, 48.0, rsplot::YAxis::Left).unwrap();
        let b = p.data_to_pixel(126.0, 48.0, rsplot::YAxis::Left).unwrap();
        (a.y, a.x, b.x + 8.0)
    };
    let magenta = |h: &mut Harness<'static>| {
        let img = h.render().expect("render");
        let mut n = 0;
        for (px, py, c) in img.enumerate_pixels() {
            let on_row = (py as f32 - y).abs() <= 4.0 && (665.0..x1).contains(&(px as f32));
            if on_row && c[0] > 200 && c[1] < 120 && c[2] > 150 {
                n += 1;
            }
        }
        n
    };
    let before = magenta(&mut h);
    p.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(48.0),
    );
    h.run();
    h.run();
    let after = magenta(&mut h);
    assert!(
        after > before,
        "magenta pixels before {before}, after {after}"
    );
}

/// silx `MedianFilterAction` sets no enabled state (actions/medfilt.py:49-60):
/// its window opens on a plot without an image.
#[test]
fn the_median_filter_button_is_enabled_without_an_image() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(400.0, 300.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            plot.show_median_filter_toolbar(ui);
        });
    h.run();
    let button = h.get_by_label("Apply a median filter on the image");
    assert!(
        format!("{button:?}").contains("disabled: false"),
        "{button:?}"
    );
}

/// silx `ScatterView` adds a `PixelIntensitiesHistoAction`, which is never
/// disabled (ScatterView.py:128).
#[test]
fn the_scatter_view_histogram_button_is_enabled_without_data() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut view = rsplot::ScatterView::new(&rs, 0);
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 130.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            view.show_toolbar(ui);
        });
    h.run();
    let button = h.get_by_label("Compute image intensity distribution");
    assert!(
        format!("{button:?}").contains("disabled: false"),
        "{button:?}"
    );
}

/// silx's standalone `ScatterToolBar` holds a `ColormapAction`, which opens the
/// dialog and is checked while it is shown (actions/control.py
/// `ColormapAction`).
#[test]
fn the_standalone_scatter_toolbar_toggles_the_colormap_dialog() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let view = Rc::new(RefCell::new(rsplot::ScatterView::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let v = view.clone();
    let mut toolbar = rsplot::ScatterToolBar::new();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 130.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            toolbar.ui(ui, &mut v.borrow_mut());
        });
    h.run();
    h.get_by_label("Change colormap").click();
    h.run();
    assert!(view.borrow().colormap_dialog_open());
    let button = h.get_by_label("Change colormap");
    assert_eq!(
        button.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    // The open dialog covers the toolbar in this single-viewport harness, so
    // press the button by keyboard.
    h.get_by_label("Change colormap").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(!view.borrow().colormap_dialog_open());
}

/// silx `StatsWidget._currentItemChanged` hands the clicked row's item to
/// `_PlotWidgetWrapper.setCurrentItem`, which makes it the plot's active one.
#[test]
fn clicking_a_stats_row_makes_that_item_active() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = rsplot::PlotWidget::new(&rs, 0);
    let red = egui::Color32::RED;
    let a = plot.add_curve_with_legend(&[0.0, 1.0], &[1.0, 2.0], red, "alpha");
    let b = plot.add_curve_with_legend(&[0.0, 1.0], &[3.0, 4.0], red, "beta");
    plot.set_active_curve(Some(b));
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .build_ui_state(
            |ui, (p, s): &mut (rsplot::PlotWidget, rsplot::StatsWidget)| {
                p.show_all_stats_widget(ui, s, None);
            },
            (plot, rsplot::StatsWidget::new()),
        );
    h.run();
    h.get_by_label("alpha").click();
    h.run();
    assert_eq!(h.state().0.active_curve(), Some(a));
}
