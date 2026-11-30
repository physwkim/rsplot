//! ScatterView drives the scatter mask panel (silx ScatterView mask dock): the
//! pencil marks points under the cursor, and the mask scatter is drawn 2.0
//! larger than the data scatter (ScatterMaskToolsWidget._updatePlotMask).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageSpec, ScatterView, ScatterVisualization, YAxis};

fn harness() -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    harness_with(&[0.0, 5.0, 10.0], &[0.0, 5.0, 10.0], &[0.0, 0.5, 1.0])
}

fn harness_with(
    x: &[f64],
    y: &[f64],
    values: &[f64],
) -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    v.set_data(x, y, values, Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 800.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut v = app_ui.borrow_mut();
            v.show_toolbar(ui);
            let response = ui
                .allocate_ui(egui::vec2(900.0, 500.0), |ui| v.show(ui))
                .inner;
            v.show_mask_panel(ui, &response);
        });
    h.step();
    h.step();
    (app, h)
}

fn mask_overlay_size(v: &ScatterView) -> Option<f32> {
    v.get_all_curves()
        .into_iter()
        .find(|&h| v.item_legend(h) == Some("scatter mask"))
        .and_then(|h| v.curve_data(h))
        .map(|d| d.marker_size)
}

#[test]
fn the_mask_scatter_is_two_larger_than_the_data_scatter() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_selection_mask(&[1, 0, 0])
        .expect("mask length matches");
    h.step();
    h.step();
    assert_eq!(mask_overlay_size(&app.borrow()), Some(8.0));
}

#[test]
fn the_mask_scatter_is_drawn_one_above_the_data_scatter() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_selection_mask(&[1, 0, 0])
        .expect("mask length matches");
    h.step();
    h.step();
    let v = app.borrow();
    let curves = v.get_all_curves();
    let z_of = |legend: &str| {
        curves
            .iter()
            .copied()
            .find(|&c| v.item_legend(c) == Some(legend))
            .map(|c| v.item_z_value(c))
    };
    let mask = z_of("scatter mask").expect("mask scatter");
    let data = v.item_z_value(v.scatter_item());
    assert_eq!(mask, data + 1.0);
}

#[test]
fn the_pencil_masks_the_points_it_is_dragged_over() {
    let (app, mut h) = harness();
    app.borrow_mut().set_mask_tools_open(true);
    // The docked panel takes a few frames to settle its width.
    for _ in 0..6 {
        h.step();
    }
    h.get_by_label("Pencil tool: (Un)Mask using a pencil P")
        .click();
    h.run();
    let p0 = app
        .borrow()
        .data_to_pixel(4.0, 4.0, YAxis::Left)
        .expect("transform cached");
    let p1 = app.borrow().data_to_pixel(6.0, 6.0, YAxis::Left).unwrap();
    h.drag_at(p0);
    h.step();
    for t in [0.25f32, 0.5, 0.75, 1.0] {
        h.hover_at(p0 + (p1 - p0) * t);
        h.step();
    }
    h.drop_at(p1);
    h.step();
    h.step();
    let mask = app.borrow().selection_mask().to_vec();
    assert_eq!(mask[1], 1, "the middle point lies on the stroke: {mask:?}");
    assert_eq!(mask[0], 0);
}

/// silx `ScatterView._maskDock` starts hidden; `_maskAction` toggles it.
#[test]
fn the_mask_panel_is_hidden_until_the_mask_action_opens_it() {
    let (app, mut h) = harness();
    assert!(!app.borrow().mask_tools_open());
    assert!(
        h.query_by_label("Pencil tool: (Un)Mask using a pencil P")
            .is_none()
    );
    app.borrow_mut().set_mask_tools_open(true);
    h.step();
    assert!(
        h.query_by_label("Pencil tool: (Un)Mask using a pencil P")
            .is_some()
    );
}

#[test]
fn the_toolbar_mask_button_opens_and_closes_the_panel() {
    let (app, mut h) = harness();
    h.get_by_label("Display/hide mask tools").click();
    h.step();
    h.step();
    assert!(app.borrow().mask_tools_open());
    assert!(
        h.query_by_label("Pencil tool: (Un)Mask using a pencil P")
            .is_some()
    );
    h.get_by_label("Display/hide mask tools").click();
    h.step();
    h.step();
    assert!(!app.borrow().mask_tools_open());
    assert!(
        h.query_by_label("Pencil tool: (Un)Mask using a pencil P")
            .is_none()
    );
}

/// silx `_adjustColorAndBrushSize`: the overlay colour is the scatter
/// colormap's cursor colour, and follows a colormap change.
#[test]
fn the_overlay_colour_follows_the_scatter_colormap() {
    let (app, mut h) = harness();
    let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()];
    let cursor = |cm: &Colormap| {
        let [r, g, b, _] = cm.cursor_color;
        [r, g, b]
    };
    let viridis = Colormap::viridis(0.0, 1.0);
    assert_eq!(
        rgb(app.borrow().scatter_mask().current_mask_color()),
        cursor(&viridis)
    );
    let gray = Colormap::new(rsplot::ColormapName::Blue, 0.0, 1.0);
    assert_ne!(cursor(&gray), cursor(&viridis));
    app.borrow_mut().set_colormap(gray.clone());
    h.step();
    assert_eq!(
        rgb(app.borrow().scatter_mask().current_mask_color()),
        cursor(&gray)
    );
}

#[test]
fn scatter_panel_groups_follow_silx_order() {
    let (app, mut h) = harness();
    app.borrow_mut().set_mask_tools_open(true);
    h.step();
    h.step();
    let y = |label: &str| {
        h.query_all_by_label(label)
            .map(|n| n.rect().min.y)
            .min_by(f32::total_cmp)
            .unwrap_or_else(|| panic!("no {label} group"))
    };
    let ys = [y("Mask"), y("Draw tools"), y("Threshold"), y("Other tools")];
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}");
}

#[test]
fn scatter_panel_docks_at_the_bottom_and_shrinks_the_plot() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    v.set_data(
        &[0.0, 5.0, 10.0],
        &[0.0, 5.0, 10.0],
        &[0.0, 0.5, 1.0],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let app = Rc::new(RefCell::new(v));
    let area = Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
    let (ac, rc) = (app.clone(), area.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let mut v = ac.borrow_mut();
            let response = v.show(ui);
            v.show_mask_panel(ui, &response);
            rc.set(response.transform.area);
        });
    h.run();
    let closed = area.get();
    app.borrow_mut().set_mask_tools_open(true);
    h.run();
    let open = area.get();
    assert!(
        open.height() < closed.height() - 100.0,
        "{closed:?} {open:?}"
    );
    assert!(open.width() > closed.width() - 1.0, "{closed:?} {open:?}");
    let tools = h.get_by_label("Draw tools").rect();
    assert!(tools.min.y >= open.max.y, "{tools:?} {open:?}");
}

fn open_panel() -> Harness<'static> {
    let (app, mut h) = harness();
    app.borrow_mut().set_mask_tools_open(true);
    h.step();
    h.step();
    h
}

/// `undoAction` / `redoAction` of `_BaseMaskToolsWidget` are icon actions in the
/// same Fusion tool buttons as `MaskToolsWidget`, not text buttons.
#[test]
fn scatter_undo_and_redo_are_framed_icon_buttons() {
    let h = open_panel();
    assert!(h.query_by_label("Undo").is_none());
    assert!(h.query_by_label("Redo").is_none());
    let undo = h.get_by_label("Undo last mask change Ctrl+Z").rect();
    let redo = h.get_by_label("Redo last undone mask change Ctrl+Y").rect();
    assert!((undo.width() - 24.0).abs() < 1.5, "{undo:?}");
    assert_eq!(redo.min.x - undo.min.x, 25.0);
}

/// silx `levelSpinBox` and `pencilSpinBox` are `QSpinBox`es with step arrows,
/// the same as in `MaskToolsWidget`.
#[test]
fn scatter_level_and_pencil_size_are_spin_boxes() {
    let mut h = open_panel();
    assert!(h.query_by_label("Increase mask level").is_some());
    h.get_by_label("Pencil tool: (Un)Mask using a pencil P")
        .click();
    h.run();
    h.get_by_label("Increase pencil size").click();
    h.run();
    let pencil = h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Pencil size:");
    assert_eq!(pencil.accesskit_node().value().as_deref(), Some("2"));
}

/// The `transparencySlider` and `pencilSlider` are Fusion `QSlider`s: the groove
/// is filled with the highlight colour left of the handle, and the
/// "Transparent"/"Opaque" captions are `<small><b>` (62 and 40 px).
#[test]
fn scatter_sliders_fill_the_groove_and_captions_are_bold() {
    let mut h = open_panel();
    // silx's 9 pt (12 px) base font: `<small>` is 7 pt, 62 px for "Transparent".
    h.ctx.global_style_mut(|s| {
        s.text_styles.get_mut(&egui::TextStyle::Body).unwrap().size = 12.0;
    });
    h.run();
    let img = h.render().expect("render");
    let r = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .next()
        .unwrap()
        .rect();
    let y = r.center().y.round() as u32;
    let left = img
        .get_pixel((r.min.x + r.width() * 0.2).round() as u32, y)
        .0;
    assert!(i32::from(left[2]) - i32::from(left[0]) > 80, "{left:?}");
    let t = h.get_by_label("Transparent").rect().width();
    assert!((t - 62.0).abs() < 2.0, "Transparent {t}");
}

/// The draw tool buttons are Fusion tool buttons, 24x23 at a 30 px pitch.
#[test]
fn scatter_draw_tools_are_framed_tool_buttons() {
    let h = open_panel();
    let rects: Vec<_> = [
        "Disable masking",
        "Rectangle selection tool: (Un)Mask a rectangular region R",
        "Pencil tool: (Un)Mask using a pencil P",
    ]
    .iter()
    .map(|t| h.get_by_label(t).rect())
    .collect();
    for r in &rects {
        assert_eq!((r.width(), r.height()), (24.0, 23.0), "{r:?}");
    }
    assert_eq!(rects[1].min.x - rects[0].min.x, 30.0);
}

/// The threshold and "Other tools" controls of `_BaseMaskToolsWidget`: push
/// buttons 25 px high, a framed `FloatEdit`, and the colormap-range icon button.
#[test]
fn scatter_threshold_controls_are_fusion_widgets() {
    let h = open_panel();
    for label in ["Mask below", "Mask not finite values"] {
        let r = h.get_by_label(label).rect();
        assert!((r.height() - 25.0).abs() < 0.6, "{label} {r:?}");
        assert!(r.width() > 170.0, "{label} {r:?}");
    }
    let refresh = h
        .get_by_label("Set min and max values from current colormap range")
        .rect();
    assert_eq!((refresh.width(), refresh.height()), (24.0, 23.0));
    let edit = h
        .get_all_by_value("0")
        .map(|n| n.rect())
        .find(|r| r.min.x < 300.0 && r.width() > 50.0)
        .expect("threshold edit");
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let font_height = rsplot::widget::form::font_height(&h.ctx, &font);
    // The whole field, its outline included: `QLineEdit::sizeHint` high.
    assert_eq!(
        edit.height(),
        rsplot::widget::form::line_edit_height(font_height),
        "{edit:?}"
    );
}

fn right_click(h: &mut Harness<'static>, at: egui::Pos2) {
    h.hover_at(at);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    h.step();
}

/// Opens the mask panel and arms the tool labelled `tool`.
fn arm_tool(app: &Rc<RefCell<ScatterView>>, h: &mut Harness<'static>, tool: &str) {
    app.borrow_mut().set_mask_tools_open(true);
    for _ in 0..6 {
        h.step();
    }
    h.get_by_label(tool).click();
    h.run();
}

const POLYGON_TOOL: &str = "Polygon selection tool: (Un)Mask a polygonal region S\n\
    Left-click to place new polygon corners\n\
    Left-click on first corner to close the polygon";

/// silx offers `ClosePolygonInteractionAction` while the scatter mask's polygon
/// tool draws (`contextMenuEvent`, PlotWidget.py:686-692); it validates the
/// polygon at its committed vertices (actions/control.py:653-680).
#[test]
fn the_scatter_mask_polygon_closes_from_the_context_menu() {
    let (app, mut h) = harness();
    arm_tool(&app, &mut h, POLYGON_TOOL);
    let px = |x, y| app.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
    for (x, y) in [(2.0, 3.0), (8.0, 3.0), (8.0, 8.0)] {
        let at = px(x, y);
        h.hover_at(at);
        h.step();
        h.drag_at(at);
        h.step();
        h.drop_at(at);
        h.step();
    }
    assert_eq!(app.borrow().selection_mask(), [0, 0, 0], "still open");
    right_click(&mut h, px(3.0, 7.0));
    h.get_by_label("Close the polygon").click();
    h.step();
    h.step();
    // Only (5, 5) lies inside the triangle.
    assert_eq!(app.borrow().selection_mask(), [0, 1, 0]);
}

#[test]
fn the_scatter_mask_rectangle_offers_no_close_the_polygon() {
    let (app, mut h) = harness();
    arm_tool(
        &app,
        &mut h,
        "Rectangle selection tool: (Un)Mask a rectangular region R",
    );
    let at = app.borrow().data_to_pixel(3.0, 7.0, YAxis::Left).unwrap();
    right_click(&mut h, at);
    assert!(h.query_by_label("Reset Zoom").is_some(), "the menu is open");
    assert!(h.query_by_label("Close the polygon").is_none());
}

const PENCIL_TOOL: &str = "Pencil tool: (Un)Mask using a pencil P";

/// The data-space size of the pencil preview ring hovering (5, 5) over a
/// 3 x 3 regular grid 1 apart in x and 4 apart in y, after `setup`: the
/// bounding box of the closed 14-point line under the dashes (silx
/// `DrawFreeHand._circle`, 13 points).
fn hovered_pencil_ring(setup: impl FnOnce(&mut ScatterView)) -> egui::Vec2 {
    let x = [0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0, 2.0];
    let y = [0.0, 0.0, 0.0, 4.0, 4.0, 4.0, 8.0, 8.0, 8.0];
    let values: Vec<f64> = (0..9).map(f64::from).collect();
    let (app, mut h) = harness_with(&x, &y, &values);
    setup(&mut app.borrow_mut());
    arm_tool(&app, &mut h, PENCIL_TOOL);
    {
        let mut v = app.borrow_mut();
        v.set_graph_x_limits(0.0, 10.0);
        v.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    }
    h.step();
    h.step();
    let px = |x, y| app.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
    let (at, unit) = (px(5.0, 5.0), px(6.0, 6.0) - px(5.0, 5.0));
    h.hover_at(at);
    h.step();
    let rings: Vec<egui::Vec2> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Path(p) if p.points.len() == 14 && p.points.first() == p.points.last() => {
                Some(egui::Rect::from_points(&p.points).size())
            }
            _ => None,
        })
        .collect();
    assert_eq!(rings.len(), 1, "one pencil preview ring");
    egui::vec2(rings[0].x / unit.x.abs(), rings[0].y / unit.y.abs())
}

/// silx `updatePencilShape` scales the pencil circle by the plot's active
/// image scale (PlotInteraction.py:1002-1017); the scatter grid is drawn
/// inside the Scatter item, never as that image.
#[test]
fn the_scatter_pencil_preview_follows_the_active_image_scale_not_the_grid() {
    let plain = hovered_pencil_ring(|_| {});
    let grid = hovered_pencil_ring(|v| v.set_visualization(ScatterVisualization::RegularGrid));
    assert!((grid - plain).length() < 1e-4, "{plain:?} vs grid {grid:?}");
    let data = [0.0f32; 4];
    let scaled = hovered_pencil_ring(|v| {
        let mut spec = ImageSpec::scalar(2, 2, &data, Colormap::viridis(0.0, 1.0));
        spec.scale = (2.0, 0.5);
        v.add_image_spec(spec);
    });
    assert!(
        (scaled.x / plain.x - 2.0).abs() < 1e-3,
        "{plain:?} -> {scaled:?}"
    );
    assert!(
        (scaled.y / plain.y - 0.5).abs() < 1e-3,
        "{plain:?} -> {scaled:?}"
    );
}
