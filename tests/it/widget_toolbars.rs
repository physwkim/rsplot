//! Every widget's `show_toolbar` is built from the silx toolbars of
//! `tools/toolbars.py`: the button order follows the silx widget, and each
//! button triggers its silx action.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::{
    CompareAlignment, CompareImages, CompareMode, ImageView, Plot1D, Plot2D, PlotInteractionMode,
    PlotWidget, ScatterView, StackView,
};
use std::cell::RefCell;
use std::rc::Rc;

fn harness<W: 'static>(
    make: impl FnOnce(&RenderState) -> W,
    draw: impl Fn(&mut egui::Ui, &mut W) + 'static,
) -> (Harness<'static>, Rc<RefCell<W>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let w = Rc::new(RefCell::new(make(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let wc = w.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| draw(ui, &mut wc.borrow_mut()));
    h.run();
    (h, w)
}

/// Button labels left to right.
fn labels(h: &Harness<'_>) -> Vec<String> {
    let mut b: Vec<(String, f32)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| {
            (
                n.accesskit_node().label().unwrap_or_default(),
                n.rect().min.x,
            )
        })
        .collect();
    b.sort_by(|a, c| a.1.total_cmp(&c.1));
    b.into_iter().map(|(l, _)| l).collect()
}

fn click<W>(h: &mut Harness<'_>, _w: &Rc<RefCell<W>>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

/// Right-click the empty end of the toolbar row, which holds the rsplot-only
/// controls of a window that has no silx options button.
fn open_extras_menu(h: &mut Harness<'_>) {
    let pos = egui::pos2(1590.0, 15.0);
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Default::default(),
        });
    }
    h.run();
}

const ZOOM_PAN: [&str; 2] = ["Zoom-in on mouse selection", "Pan the view"];
const OUTPUT: [&str; 3] = [
    "Copy a snapshot of the plot into the clipboard",
    "Save curve/image/plot snapshot dialog",
    "Open print dialog",
];
const CURVE: [&str; 7] = [
    "Auto-scale the graph",
    "Enable x-axis auto-scale when checked.\nIf unchecked, x-axis does not change when reseting zoom.",
    "Enable y-axis auto-scale when checked.\nIf unchecked, y-axis does not change when reseting zoom.",
    "X-axis scale is linear",
    "Y-axis scale is linear",
    "Toggle grid (on/off)",
    "Change curve line and markers style",
];
const ASPECT_ORIGINS: [&str; 3] = [
    "Aspect ratio is not kept",
    "X-axis origin is on the left",
    "Y-axis origin is at the bottom",
];

fn expect(parts: &[&[&str]]) -> Vec<String> {
    parts
        .iter()
        .flat_map(|p| p.iter().map(|s| s.to_string()))
        .collect()
}

/// The labels of the main row: silx toolbars only, without the overflow menu.
fn main_row(h: &Harness<'_>) -> Vec<String> {
    labels(h)
        .into_iter()
        .filter(|l| l != "Plot options")
        .collect()
}

#[test]
fn plot_window_order_is_interactive_curve_aspect_origins_output() {
    let (h, _) = harness(
        |rs| PlotWidget::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    let mut curve = CURVE;
    curve[3] = "Logarithmic x-axis when checked";
    curve[4] = "Logarithmic y-axis when checked";
    assert_eq!(
        main_row(&h),
        expect(&[&ZOOM_PAN, &curve, &ASPECT_ORIGINS, &OUTPUT])
    );
}

#[test]
fn plot1d_order_is_interactive_with_axes_curve_origin_roi_fit_output() {
    let (h, _) = harness(
        |rs| Plot1D::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    assert_eq!(
        main_row(&h),
        expect(&[
            &["Zoom-in on mouse selection", "Zoom axes", "Pan the view"],
            &CURVE,
            &["X-axis origin is on the left"],
            &["Regions Of Interest", "Open a fit dialog"],
            &OUTPUT,
        ])
    );
}

const IMAGE: [&str; 5] = [
    "Auto-scale the graph",
    "Change colormap",
    "Aspect ratio is not kept",
    "X-axis origin is on the left",
    "Y-axis origin is at the bottom",
];

#[test]
fn plot2d_order_is_interactive_image_tools_output_profile() {
    let (h, _) = harness(
        |rs| Plot2D::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    assert_eq!(
        main_row(&h),
        expect(&[
            &ZOOM_PAN,
            &IMAGE,
            &[
                "Show plot axis when checked, otherwise hide them",
                "Show/Hide the colorbar",
                "Display/hide mask tools"
            ],
            &OUTPUT,
            &["Profile tool", "Profile modes", "Clear the profiles"],
        ])
    );
}

#[test]
fn stack_view_toolbar_is_the_plot2d_toolbar() {
    let (h, _) = harness(
        |rs| StackView::new(rs, 0),
        |ui, s| {
            s.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    let mut image = IMAGE.map(String::from);
    image[2] = "Aspect ratio is not kept".into();
    assert_eq!(&l[..2], &ZOOM_PAN);
    assert_eq!(&l[2..7], &image);
}

#[test]
fn image_view_toolbar_starts_with_the_plot2d_toolbar() {
    let (h, _) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    assert_eq!(&l[..2], &ZOOM_PAN);
    assert_eq!(&l[2..7], &IMAGE);
}

#[test]
fn scatter_view_order_is_interactive_scatter_extras_output() {
    let (h, _) = harness(
        |rs| ScatterView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    assert_eq!(&l[..2], &ZOOM_PAN, "{l:?}");
    // silx ScatterToolBar: reset, X/Y log, aspect, grid, colormap, visualization.
    assert_eq!(l[2], "Auto-scale the graph", "{l:?}");
    assert_eq!(
        &l[3..5],
        &[
            "Logarithmic x-axis when checked",
            "Logarithmic y-axis when checked"
        ],
        "{l:?}"
    );
    assert_eq!(l[5], "Aspect ratio is not kept", "{l:?}");
    assert_eq!(
        &l[6..8],
        &["Toggle grid (on/off)", "Change colormap"],
        "{l:?}"
    );
    assert!(l[8].starts_with("Set scatter visualization"), "{l:?}");
    assert_eq!(&l[l.len() - 3..], &OUTPUT, "{l:?}");
}

#[test]
fn scatter_view_has_no_colorbar_button() {
    // silx ScatterView has no ColorBarAction: its colorbar is always shown.
    let (h, _) = harness(
        |rs| ScatterView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    assert!(l.iter().all(|s| !s.contains("colorbar")), "{l:?}");
}

#[test]
fn scatter_view_profile_group_sits_before_output_and_arms_the_tool() {
    // silx ScatterProfileToolBar (profile tool, its modes, clear) precedes the
    // OutputToolBar; the tool button arms the line profile.
    let (mut h, w) = harness(
        |rs| ScatterView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    let n = l.len();
    assert_eq!(
        &l[n - 6..n - 3],
        &["Profile tool", "Profile modes", "Clear the profiles"],
        "{l:?}"
    );
    assert!(!w.borrow().profile_mode());
    click(&mut h, &w, "Profile tool");
    assert!(w.borrow().profile_mode());
    click(&mut h, &w, "Profile tool");
    assert!(!w.borrow().profile_mode());
}

#[test]
fn compare_images_modes_are_silx_dropdown_buttons_and_a_keypoints_toggle() {
    // silx CompareImagesToolBar: VisualizationModeToolButton,
    // AlignmentModeToolButton and the keypoints action, each one button.
    let (mut h, w) = harness(
        |rs| CompareImages::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    for want in [
        "Vertical compare mode",
        "Align images on their upper-left pixel",
        "Display/hide alignment keypoints",
    ] {
        assert!(l.iter().any(|s| s == want), "{want}: {l:?}");
    }
    assert!(l.iter().all(|s| s != "A-B" && s != "½"), "{l:?}");
    click(&mut h, &w, "Vertical compare mode");
    click(&mut h, &w, "Horizontal compare mode");
    assert_eq!(w.borrow().mode(), CompareMode::SplitHorizontal);
    click(&mut h, &w, "Align images on their upper-left pixel");
    click(&mut h, &w, "Center images");
    assert_eq!(w.borrow().alignment(), CompareAlignment::Center);
    assert!(!w.borrow().keypoints_visible());
    click(&mut h, &w, "Display/hide alignment keypoints");
    assert!(w.borrow().keypoints_visible());
}

#[test]
fn compare_images_toolbar_is_silx_order_with_the_rest_in_the_extras_menu() {
    // silx CompareImages: InteractiveModeToolBar, ImageToolBar (reset,
    // colormap, aspect, X/Y origin), CompareImagesToolBar. The rsplot-only
    // buttons sit in the options menu.
    let (mut h, _w) = harness(
        |rs| CompareImages::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    assert_eq!(
        l,
        [
            "Zoom-in on mouse selection",
            "Pan the view",
            "Auto-scale the graph",
            "Change colormap",
            "Aspect ratio is kept",
            "X-axis origin is on the left",
            "Y-axis origin is at the bottom",
            "Vertical compare mode",
            "Align images on their upper-left pixel",
            "Display/hide alignment keypoints",
        ],
        "{l:?}"
    );
    open_extras_menu(&mut h);
    for want in [
        "X-axis scale is linear",
        "Y-axis scale is linear",
        "Enable x-axis auto-scale when checked.\nIf unchecked, x-axis does not change when reseting zoom.",
        "Enable y-axis auto-scale when checked.\nIf unchecked, y-axis does not change when reseting zoom.",
        "Toggle grid (on/off)",
        "Change curve line and markers style",
        "Copy a snapshot of the plot into the clipboard",
        "Save curve/image/plot snapshot dialog",
        "Open print dialog",
        "Enable crosshair cursor when checked",
    ] {
        assert!(h.query_by_label(want).is_some(), "{want}");
    }
}

#[test]
fn plot_window_buttons_trigger_their_actions() {
    let (mut h, w) = harness(
        |rs| PlotWidget::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    click(&mut h, &w, "Pan the view");
    assert_eq!(w.borrow().interaction_mode(), PlotInteractionMode::Pan);
    click(&mut h, &w, "Zoom-in on mouse selection");
    assert_eq!(w.borrow().interaction_mode(), PlotInteractionMode::Zoom);
    click(&mut h, &w, "Logarithmic x-axis when checked");
    assert!(w.borrow().is_x_logarithmic());
    click(&mut h, &w, "Logarithmic y-axis when checked");
    assert!(w.borrow().is_y_logarithmic());
    click(&mut h, &w, "Toggle grid (on/off)");
    assert!(w.borrow().graph_grid());
}

#[test]
fn plot2d_origin_button_inverts_the_axis_through_its_menu() {
    let (mut h, w) = harness(
        |rs| Plot2D::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    assert!(!w.borrow().is_x_inverted());
    click(&mut h, &w, "X-axis origin is on the left");
    click(&mut h, &w, "Set X-axis origin on the right");
    assert!(w.borrow().is_x_inverted());
}

#[test]
fn scatter_view_toolbar_opens_the_visualization_menu() {
    let (mut h, _w) = harness(
        |rs| ScatterView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let viz = labels(&h)
        .into_iter()
        .find(|l| l.starts_with("Set scatter visualization"))
        .expect("visualization button");
    click(&mut h, &_w, &viz);
    assert!(h.query_by_label("Solid").is_some());
}

#[test]
fn plot1d_zoom_axes_is_the_zoom_buttons_dropdown() {
    // silx `ZoomModeAction` (MenuButtonPopup): a 32px face and a 12px arrow
    // part side by side, then the next toolbar button 1px later.
    let (h, _) = harness(
        |rs| Plot1D::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    let rect = |label: &str| h.get_by_label(label).rect();
    let (zoom, arrow, pan) = (
        rect("Zoom-in on mouse selection"),
        rect("Zoom axes"),
        rect("Pan the view"),
    );
    assert_eq!(zoom.size(), egui::vec2(32.0, 31.0));
    assert_eq!(arrow.size(), egui::vec2(12.0, 31.0));
    assert_eq!(arrow.min.x - zoom.max.x, 0.0);
    assert_eq!(arrow.min.y, zoom.min.y);
    assert_eq!(pan.min.x - arrow.max.x, 1.0);
}

#[test]
fn plot1d_zoom_axes_menu_has_the_silx_section_and_chord_labels() {
    // silx `ZoomEnabledAxesMenu`: section "Enabled axes", entries carry the
    // wheel chord that zooms only that axis (tools/menus.py:54-57).
    let (mut h, _) = harness(
        |rs| Plot1D::new(rs, 0),
        |ui, p| {
            p.show_toolbar(ui);
        },
    );
    h.get_by_label("Zoom axes").click();
    h.run();
    assert!(h.query_by_label("Enabled axes").is_some());
    assert!(h.query_by_label("X axis (Alt+Wheel)").is_some());
    assert!(h.query_by_label("Y left axis (Shift+Wheel)").is_some());
    assert!(h.query_by_label("Y right axis (Shift+Wheel)").is_some());
}

#[test]
fn image_view_toolbar_has_the_show_side_histograms_action() {
    // silx ImageView adds ShowSideHistogramsAction (checked) and
    // AggregationModeAction to its main toolbar.
    let (mut h, w) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    assert!(w.borrow().is_side_histogram_displayed());
    click(&mut h, &w, "Show/hide side histogram");
    h.run();
    assert!(!w.borrow().is_side_histogram_displayed());
    click(&mut h, &w, "Show/hide side histogram");
    h.run();
    assert!(w.borrow().is_side_histogram_displayed());
}

#[test]
fn image_view_toolbar_is_one_row_and_the_rsplot_buttons_sit_in_the_overflow_menu() {
    let (mut h, _w) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let rsplot_only = ["alpha", "Show/hide the colorbar", "interp"];
    let l = main_row(&h);
    for label in rsplot_only {
        assert!(
            !l.iter().any(|x| x == label),
            "{label} on the main row: {l:?}"
        );
    }
    let ys: Vec<(f32, String)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| {
            (
                n.rect().min.y,
                n.accesskit_node().label().unwrap_or_default(),
            )
        })
        .filter(|(_, label)| label != "Plot options")
        .collect();
    assert!(
        ys.iter().all(|(y, _)| (y - ys[0].0).abs() < 1.0),
        "second row: {ys:?}"
    );
    // The options menu holds them.
    open_extras_menu(&mut h);
    let l = labels(&h);
    for label in rsplot_only {
        assert!(
            l.iter().any(|x| x == label),
            "{label} missing from the menu: {l:?}"
        );
    }
}

#[test]
fn image_view_toolbar_has_no_show_axis_or_colorbar_button() {
    let (h, _) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    for absent in [
        "Show plot axis when checked, otherwise hide them",
        "Show/Hide the colorbar",
    ] {
        assert!(!l.iter().any(|b| b == absent), "{absent}: {l:?}");
    }
    assert!(l.iter().any(|b| b == "Display/hide mask tools"), "{l:?}");
}

#[test]
fn image_view_side_histogram_and_aggregation_buttons_follow_the_mask_button() {
    let (h, _) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    let l = main_row(&h);
    assert_eq!(
        &l[..13],
        expect(&[
            &ZOOM_PAN,
            &IMAGE,
            &[
                "Display/hide mask tools",
                "Show/hide side histogram",
                "Enable/disable filter on the image"
            ],
            &OUTPUT,
        ])
    );
}

/// silx `AggregationModeAction`: an `InstantPopup` tool button whose menu
/// lists the checkable `No filter`/`Max filter`/`Mean filter`/`Min filter`.
#[test]
fn image_view_aggregation_button_opens_the_silx_filter_menu() {
    let (mut h, w) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    h.get_by_label("Enable/disable filter on the image").click();
    h.run();
    let y = |l: &str| h.get_by_label(l).rect().min.y;
    let order = [
        y("No filter"),
        y("Max filter"),
        y("Mean filter"),
        y("Min filter"),
    ];
    assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
    h.get_by_label("Mean filter").click();
    h.run();
    assert_eq!(w.borrow().aggregation(), rsplot::AggregationMode::Mean);
}

/// The `InstantPopup` arrow of the aggregation button, where Qt puts it:
/// `QCommonStyle` `CC_ToolButton` gives it a 6x6 rect 8 px in from the right and
/// bottom edges (`qcommonstyle.cpp:3482-3488`), in which
/// `qt_fusion_draw_arrow` centres a 6x3 down triangle
/// (`qfusionstyle.cpp:148-176`), so it half covers its first row.
#[test]
fn image_view_aggregation_button_draws_the_popup_arrow() {
    let (mut h, _w) = harness(
        |rs| ImageView::new(rs, 0),
        |ui, v| {
            v.show_toolbar(ui);
        },
    );
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    let r = h.get_by_label("Enable/disable filter on the image").rect();
    let (right, bottom) = (r.max.x as u32, r.max.y as u32);
    // Inked columns of each row of the button's bottom-right corner, as offsets
    // from its right and bottom edges; the last column is bare background.
    let ink: Vec<(u32, Vec<u32>)> = (2..=9)
        .rev()
        .filter_map(|up| {
            let y = bottom - up;
            let ground = img.get_pixel(right - 1, y)[0];
            let columns: Vec<u32> = (2..=9)
                .rev()
                .filter(|&left| img.get_pixel(right - left, y)[0].abs_diff(ground) > 8)
                .collect();
            (!columns.is_empty()).then_some((up, columns))
        })
        .collect();
    assert_eq!(
        ink,
        [
            (7, vec![8, 7, 6, 5, 4, 3]),
            (6, vec![8, 7, 6, 5, 4, 3]),
            (5, vec![7, 6, 5, 4]),
            (4, vec![6, 5]),
        ]
    );
}
