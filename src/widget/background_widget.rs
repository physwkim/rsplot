//! Strip/SNIP background configuration (silx `gui/fit/BackgroundWidget.py`).

use egui_wgpu::RenderState;

use crate::core::background::{
    BackgroundAlgorithm, BackgroundCurves, BackgroundParams, compute_backgrounds,
};
use crate::core::plot::PlotId;
use crate::core::transform::YAxis;
use crate::widget::detached::{Modal, exec_message_box};
use crate::widget::fit_widget::{qt_spin_box_sized, step_by_one, step_by_two};
use crate::widget::form::{self, IntValidator, LineEditSpec, committed_line_edit};
use crate::widget::high_level::PlotWidget;
use crate::widget::icons;
use crate::widget::palette::FusionEnabled;
use crate::widget::print_dialog::escape_rejects;

const STRIP_WIDTH_RANGE: (usize, usize) = (1, 100);
pub(crate) const SNIP_WIDTH_RANGE: (usize, usize) = (0, 300);
/// silx sets only the minimum; 99 is `QSpinBox`'s default maximum.
const SMOOTHING_WIDTH_RANGE: (usize, usize) = (3, 99);
pub(crate) const ANCHOR_MAX: u32 = 16384 * 4;
/// silx `BackgroundDialog.sizeHint`.
const DIALOG_SIZE: egui::Vec2 = egui::vec2(960.0, 711.0);
/// The preview's least height, silx `PlotWidget.minimumSizeHint`.
const PREVIEW_MIN_HEIGHT: f32 = 10.0;

/// The margins and spacing of the parameters' `QGridLayout` in Qt's style.
const GRID_MARGIN: f32 = 9.0;
const GRID_SPACING: f32 = 6.0;
/// silx's `anchorsLayout.setSpacing(2)`, and both dialog layouts'.
const BOX_SPACING: f32 = 2.0;
const BUTTON_HEIGHT: f32 = 25.0;
/// A `QCheckBox`'s indicator and the gap before its text.
const CHECKBOX_INDICATOR: f32 = 20.0;

/// Lay `add` out in `rect`, left to right and centred in its height.
fn cell(ui: &mut egui::Ui, rect: egui::Rect, add: impl FnOnce(&mut egui::Ui)) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(layout), add);
}

/// silx's `stripIterValue`: an integer `QLineEdit`, read when the edit ends;
/// `getParameters` reads an empty text as 0.
fn strip_iterations_edit(ui: &mut egui::Ui, value: &mut usize, caption: egui::Id) {
    let spec = LineEditSpec {
        align: egui::Align::LEFT,
        ..LineEditSpec::FLOAT_EDIT
    }
    .at_size_hint(ui);
    let validator = IntValidator {
        bottom: 0,
        top: i32::MAX,
    };
    let id = ui.make_persistent_id("background_strip_iterations");
    let text = value.to_string();
    let (response, ended) = committed_line_edit(ui, id, &text, &validator, spec);
    response.labelled_by(caption).on_hover_text(
        "Number of iterations for strip algorithm.\n\
         If greater than 999, an 2nd pass of strip filter is applied to remove \
         artifacts created by first pass.",
    );
    match ended {
        Some((_, Some(v))) => *value = v.unsigned_abs() as usize,
        Some((text, None)) if text.is_empty() => *value = 0,
        _ => {}
    }
}

/// Parameter panel plus a plot of the data and its strip and SNIP backgrounds
/// (silx `BackgroundWidget`).
pub struct BackgroundWidget {
    params: BackgroundParams,
    data: Option<(Vec<f64>, Vec<f64>)>,
    xlimits: Option<(f64, f64)>,
    curves: Option<BackgroundCurves>,
    plot: PlotWidget,
}

impl BackgroundWidget {
    /// `plot_id` names the preview plot's GPU resources.
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        let mut plot = PlotWidget::new(render_state, plot_id);
        plot.set_graph_x_label("X");
        plot.set_graph_y_label("Y", YAxis::Left);
        // Only new data resets the zoom (`Self::update`).
        plot.set_auto_reset_zoom(false);
        Self {
            params: BackgroundParams::default(),
            data: None,
            xlimits: None,
            curves: None,
            plot,
        }
    }

    /// The preview plot (silx `graphWidget`).
    pub fn plot(&self) -> &PlotWidget {
        &self.plot
    }

    pub fn plot_mut(&mut self) -> &mut PlotWidget {
        &mut self.plot
    }

    pub fn parameters(&self) -> BackgroundParams {
        self.params
    }

    /// silx `setParameters`: each value goes through its spin box, which clamps
    /// it to the box's range; `StripThreshold` is not settable (fixed to 1.0).
    pub fn set_parameters(&mut self, p: BackgroundParams) {
        self.params = BackgroundParams {
            strip_width: p
                .strip_width
                .clamp(STRIP_WIDTH_RANGE.0, STRIP_WIDTH_RANGE.1),
            snip_width: p.snip_width.clamp(SNIP_WIDTH_RANGE.0, SNIP_WIDTH_RANGE.1),
            smoothing_width: p
                .smoothing_width
                .clamp(SMOOTHING_WIDTH_RANGE.0, SMOOTHING_WIDTH_RANGE.1),
            anchors: p.anchors.map(|a| a.min(ANCHOR_MAX)),
            strip_threshold: BackgroundParams::default().strip_threshold,
            ..p
        };
        self.update(false);
    }

    /// silx `setData(x, y, xmin, xmax)`; `xlimits` is the X range to display.
    pub fn set_data(&mut self, x: Vec<f64>, y: Vec<f64>, xlimits: Option<(f64, f64)>) {
        self.data = Some((x, y));
        self.xlimits = xlimits;
        self.update(true);
    }

    pub fn curves(&self) -> Option<&BackgroundCurves> {
        self.curves.as_ref()
    }

    /// The X range `set_data` was given to display.
    pub fn xlimits(&self) -> Option<(f64, f64)> {
        self.xlimits
    }

    /// silx `_update`: replace the three curves; the zoom reset sees the input
    /// data alone, and the X range of `set_data` wins over the user's.
    fn update(&mut self, reset_zoom: bool) {
        let Some((x, y)) = &self.data else {
            return;
        };
        let curves = compute_backgrounds(x, y, &self.params);
        self.plot.clear_curves();
        for (legend, values) in [
            ("Input Data", y),
            ("Strip Background", &curves.strip),
            ("SNIP Background", &curves.snip),
        ] {
            let first = self.plot.get_all_curves().is_empty();
            let handle = self.plot.add_curve_auto(x, values);
            self.plot.set_item_legend(handle, legend);
            if first && reset_zoom {
                self.plot.reset_zoom();
            }
        }
        if let Some((min, max)) = self.xlimits {
            self.plot.set_graph_x_limits(min, max);
        }
        self.curves = Some(curves);
    }

    /// Draw the panel over the preview plot, which takes the remaining space;
    /// returns whether a parameter changed.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        self.show_above(ui, 0.0)
    }

    /// [`Self::show`], leaving `below` points free under the plot.
    fn show_above(&mut self, ui: &mut egui::Ui, below: f32) -> bool {
        ui.scope(|ui| {
            // silx's `mainLayout.setSpacing(2)`, not the plot's.
            let spacing = ui.spacing().item_spacing;
            ui.spacing_mut().item_spacing.y = BOX_SPACING;
            let changed = ui.scope(|ui| self.parameters_ui(ui)).inner;
            let height = (ui.available_height() - below).max(PREVIEW_MIN_HEIGHT);
            let size = egui::vec2(ui.available_width(), height);
            ui.allocate_ui(size, |ui| {
                ui.spacing_mut().item_spacing = spacing;
                self.plot.show(ui)
            });
            changed
        })
        .inner
    }

    fn parameters_ui(&mut self, ui: &mut egui::Ui) -> bool {
        crate::widget::palette::qwidget_defaults(ui);
        let mut p = self.params;
        let font = form::body_text_font(ui);
        let smoothing_text = "Smoothing Width (Savitsky-Golay)";
        // Column 0 is the check box's size hint, column 2 the line edit's.
        let text_width =
            crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, smoothing_text);
        let label_width = CHECKBOX_INDICATOR + text_width;
        let edit = LineEditSpec::FLOAT_EDIT.at_size_hint(ui).size;
        let value_width = edit.map_or(0.0, |size| size.x);
        let combo = icons::fusion_combo_height(
            crate::widget::qt_font_metrics::height(ui.ctx(), &font),
            false,
        );
        let line = form::body_line_edit_height(ui);
        let spin = form::body_spin_box_height(ui);
        let heights = [combo, spin, line, spin, spin, spin];
        let min_width = 2.0 * GRID_MARGIN + label_width + value_width + 3.0 * GRID_SPACING;
        let height = heights.iter().sum::<f32>() + 5.0 * GRID_SPACING + 2.0 * GRID_MARGIN;
        let size = egui::vec2(ui.available_width().max(min_width), height);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let inner = rect.shrink(GRID_MARGIN);
        let mut top = inner.top();
        let rows = heights.map(|h| {
            let row = egui::Rect::from_min_size(
                egui::pos2(inner.left(), top),
                egui::vec2(inner.width(), h),
            );
            top += h + GRID_SPACING;
            row
        });
        let label_cell = |row: egui::Rect| row.with_max_x(row.left() + label_width);
        // The empty column 3, spanned by the anchors only, ends the grid.
        let value_cell = |row: egui::Rect, height: f32| {
            let min = egui::pos2(
                row.right() - GRID_SPACING - value_width,
                row.center().y - (height / 2.0).floor(),
            );
            egui::Rect::from_min_size(min, egui::vec2(value_width, height))
        };
        let caption = |ui: &mut egui::Ui, row: usize, text: &str| {
            let mut id = egui::Id::NULL;
            // `QLabel` centres its line in the cell with the half pixel
            // rounded up; egui's centring would round it down.
            let cell_rect = label_cell(rows[row]);
            let font = egui::TextStyle::Body.resolve(ui.style());
            let down = crate::widget::qt_font_metrics::drawn_text_offset(
                cell_rect.height(),
                crate::widget::qt_font_metrics::height(ui.ctx(), &font),
            ) + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
            let top = cell_rect.with_min_y(cell_rect.top() + down);
            ui.scope_builder(egui::UiBuilder::new().max_rect(top), |ui| {
                id = icons::qt_label(ui, text).id
            });
            id
        };

        caption(ui, 0, "Background algorithm");
        cell(ui, value_cell(rows[0], combo), |ui| {
            let selected = match p.algorithm {
                BackgroundAlgorithm::Strip => "Strip",
                BackgroundAlgorithm::Snip => "Snip",
            };
            icons::fusion_combo(
                ui,
                "background_algorithm",
                Some(value_width),
                None,
                selected,
                |ui| {
                    ui.selectable_value(&mut p.algorithm, BackgroundAlgorithm::Strip, "Strip");
                    ui.selectable_value(&mut p.algorithm, BackgroundAlgorithm::Snip, "Snip");
                },
            );
        });
        let strip = p.algorithm == BackgroundAlgorithm::Strip;
        let id = caption(ui, 1, "Strip Width");
        cell(ui, value_cell(rows[1], spin), |ui| {
            ui.fusion_enabled_ui(strip, |ui| {
                qt_spin_box_sized(
                    ui,
                    &mut p.strip_width,
                    STRIP_WIDTH_RANGE.0..=STRIP_WIDTH_RANGE.1,
                    step_by_one,
                    id,
                    "",
                    value_width,
                );
            });
        });
        let id = caption(ui, 2, "Strip Iterations");
        cell(ui, value_cell(rows[2], line), |ui| {
            ui.fusion_enabled_ui(strip, |ui| {
                strip_iterations_edit(ui, &mut p.strip_iterations, id);
            });
        });
        let id = caption(ui, 3, "Snip Width");
        cell(ui, value_cell(rows[3], spin), |ui| {
            ui.fusion_enabled_ui(!strip, |ui| {
                qt_spin_box_sized(
                    ui,
                    &mut p.snip_width,
                    SNIP_WIDTH_RANGE.0..=SNIP_WIDTH_RANGE.1,
                    step_by_one,
                    id,
                    "",
                    value_width,
                );
            });
        });
        let mut smoothing_id = egui::Id::NULL;
        cell(ui, label_cell(rows[4]), |ui| {
            smoothing_id = icons::fusion_checkbox(ui, &mut p.smoothing, smoothing_text).id;
        });
        cell(ui, value_cell(rows[4], spin), |ui| {
            ui.fusion_enabled_ui(p.smoothing, |ui| {
                qt_spin_box_sized(
                    ui,
                    &mut p.smoothing_width,
                    SMOOTHING_WIDTH_RANGE.0..=SMOOTHING_WIDTH_RANGE.1,
                    step_by_two,
                    smoothing_id,
                    "",
                    value_width,
                );
            });
        });
        // The check box and the four spin boxes share the row equally.
        let share = (rows[5].width() - 4.0 * BOX_SPACING) / 5.0;
        let part = |i: usize| {
            let at = |i: usize| (i as f32 * (share + BOX_SPACING)).round();
            let left = rows[5].left();
            rows[5]
                .with_min_x(left + at(i))
                .with_max_x(left + at(i + 1) - BOX_SPACING)
        };
        let mut flag = egui::Id::NULL;
        cell(ui, part(0), |ui| {
            flag = icons::fusion_checkbox(ui, &mut p.anchors_enabled, "Use anchors")
                .on_hover_text("Define X coordinates of points that must remain fixed")
                .id;
        });
        for (i, anchor) in p.anchors.iter_mut().enumerate() {
            let slot = part(i + 1);
            cell(ui, slot, |ui| {
                // The spin box's ids and accessible name need a node of its own.
                let rect = egui::Rect::from_min_size(slot.min, egui::Vec2::ZERO);
                let name = ui.interact(rect, flag.with(i), egui::Sense::hover());
                name.widget_info(|| {
                    let text = format!("Anchor {}", i + 1);
                    egui::WidgetInfo::labeled(egui::Role::Label, true, text)
                });
                ui.fusion_enabled_ui(p.anchors_enabled, |ui| {
                    qt_spin_box_sized(
                        ui,
                        anchor,
                        0..=ANCHOR_MAX,
                        step_by_one,
                        name.id,
                        "",
                        slot.width(),
                    );
                });
            });
        }
        let changed = p != self.params;
        if changed {
            self.set_parameters(p);
        }
        changed
    }
}

/// A `QPushButton` with `setAutoDefault(False)`: Enter on it presses nothing.
fn plain_button(ui: &mut egui::Ui, text: &str) -> bool {
    let button = icons::push_button(ui, text, None, false, false);
    icons::clicked_without_enter(ui, &button)
}

/// Modal dialog around [`BackgroundWidget`] (silx `BackgroundDialog`).
pub struct BackgroundDialog {
    widget: BackgroundWidget,
    /// Held while the dialog is open.
    modal: Option<Modal>,
    output: Option<BackgroundParams>,
}

/// How a [`BackgroundDialog`] was closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundDialogResult {
    Accepted(BackgroundParams),
    Rejected,
}

impl BackgroundDialog {
    /// `plot_id` names the preview plot's GPU resources.
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        Self {
            widget: BackgroundWidget::new(render_state, plot_id),
            modal: None,
            output: None,
        }
    }

    pub fn widget(&self) -> &BackgroundWidget {
        &self.widget
    }

    pub fn widget_mut(&mut self) -> &mut BackgroundWidget {
        &mut self.widget
    }

    pub fn open(&mut self) {
        self.modal.get_or_insert_with(Modal::open);
    }

    pub fn is_open(&self) -> bool {
        self.modal.is_some()
    }

    /// Parameters of the last accepted run (silx `output`).
    pub fn output(&self) -> Option<BackgroundParams> {
        self.output
    }

    pub fn accept(&mut self) {
        self.output = Some(self.widget.parameters());
        self.modal = None;
    }

    pub fn reject(&mut self) {
        self.modal = None;
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<BackgroundDialogResult> {
        let modal = self.modal.as_ref()?;
        let mut result = None;
        let mut open = true;
        // `QWidget::adjustSize` bounds a window's first size to 2/3 of the
        // screen.
        let size = DIALOG_SIZE.min(ctx.content_rect().size() * (2.0 / 3.0));
        let window = egui::Window::new("Strip and Snip Configuration Window")
            .open(&mut open)
            .collapsible(false)
            // The first pass's content sets the size: a `default_size` would
            // include the title bar, whose height is the style's.
            .default_size(egui::Vec2::ZERO)
            .show(ctx, |ui| {
                // silx's dialog layout has no margins; take back the window's.
                let margin = egui::Margin::ZERO - ui.spacing().window_margin;
                egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
                    if ui.is_sizing_pass() {
                        ui.set_min_size(size);
                    }
                    // Before the contents, as `escape_rejects` asks.
                    if escape_rejects(ui) {
                        result = Some(false);
                    }
                    ui.spacing_mut().item_spacing.y = BOX_SPACING;
                    self.widget.show_above(ui, BUTTON_HEIGHT + BOX_SPACING);
                    // Sized to one row, so the right-to-left layout takes no
                    // height from the window.
                    let row = egui::vec2(ui.available_width(), BUTTON_HEIGHT);
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    ui.allocate_ui_with_layout(row, layout, |ui| {
                        ui.spacing_mut().item_spacing.x = BOX_SPACING;
                        if plain_button(ui, "Cancel") {
                            result = Some(false);
                        }
                        if plain_button(ui, "OK") {
                            result = Some(true);
                        }
                    });
                });
            });
        if let Some(window) = window {
            exec_message_box(ctx, modal.id(), &window.response);
        }
        // The title-bar close button is QDialog's reject.
        if !open {
            result = Some(false);
        }
        match result {
            Some(true) => {
                self.accept();
                Some(BackgroundDialogResult::Accepted(self.widget.parameters()))
            }
            Some(false) => {
                self.reject();
                Some(BackgroundDialogResult::Rejected)
            }
            None => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    /// Whether a pass of another of the application's windows is handed the
    /// text typed into it.
    pub(crate) fn other_window_takes_text(ctx: &egui::Context) -> bool {
        let id = egui::ViewportId::from_hash_of("other");
        let raw = egui::RawInput {
            viewport_id: id,
            viewports: std::iter::once((id, Default::default())).collect(),
            events: vec![egui::Event::Text("a".into())],
            ..Default::default()
        };
        let mut taken = false;
        let mut out = ctx.run_ui(raw, |ui| {
            let text = |e: &egui::Event| matches!(e, egui::Event::Text(_));
            taken = ui.input(|i| i.events.iter().any(text));
        });
        out.textures_delta.clear();
        taken
    }

    fn render_state() -> RenderState {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        rs
    }

    fn widget() -> BackgroundWidget {
        BackgroundWidget::new(&render_state(), 7)
    }

    fn dialog() -> BackgroundDialog {
        BackgroundDialog::new(&render_state(), 7)
    }

    fn curve() -> (Vec<f64>, Vec<f64>) {
        let x: Vec<f64> = (0..60).map(f64::from).collect();
        let y = x
            .iter()
            .map(|&v| 50.0 * (-(v - 30.0).powi(2) / 20.0).exp() + 10.0)
            .collect();
        (x, y)
    }

    #[test]
    fn set_data_computes_the_preview_curves() {
        let mut w = widget();
        assert!(w.curves().is_none());
        let (x, y) = curve();
        w.set_data(x, y, None);
        assert_eq!(w.curves().unwrap().strip.len(), 60);
    }

    #[test]
    fn set_parameters_recomputes_the_preview() {
        let mut w = widget();
        let (x, y) = curve();
        w.set_data(x, y.clone(), None);
        let flat = w.curves().unwrap().strip.clone();
        assert_eq!(flat, y, "zero iterations leave the data untouched");
        w.set_parameters(BackgroundParams {
            strip_width: 2,
            strip_iterations: 300,
            ..Default::default()
        });
        assert!(w.curves().unwrap().strip[30] < y[30] - 20.0);
        assert_eq!(w.parameters().strip_iterations, 300);
    }

    #[test]
    fn set_parameters_clamps_to_the_spin_box_ranges() {
        let mut w = widget();
        w.set_parameters(BackgroundParams {
            strip_width: 500,
            snip_width: 1000,
            smoothing_width: 1,
            anchors: [u32::MAX, 5, 0, 0],
            strip_threshold: 3.0,
            ..Default::default()
        });
        let p = w.parameters();
        assert_eq!(
            (p.strip_width, p.snip_width, p.smoothing_width),
            (100, 300, 3)
        );
        assert_eq!(p.anchors, [16384 * 4, 5, 0, 0]);
        assert_eq!(p.strip_threshold, 1.0);
        w.set_parameters(BackgroundParams {
            strip_width: 0,
            ..Default::default()
        });
        assert_eq!(w.parameters().strip_width, 1);
        // The smoothing QSpinBox keeps Qt's default maximum of 99.
        w.set_parameters(BackgroundParams {
            smoothing_width: 500,
            ..Default::default()
        });
        assert_eq!(w.parameters().smoothing_width, 99);
    }

    #[test]
    fn the_smoothing_spin_arrows_step_by_two() {
        let (w, mut h) = smoothing_harness(3);
        arrow(&h, "Increase value", SMOOTHING_ARROW).click();
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 5);
        for _ in 0..2 {
            arrow(&h, "Decrease value", SMOOTHING_ARROW).click();
            h.run();
        }
        assert_eq!(
            w.borrow().parameters().smoothing_width,
            3,
            "stops at the minimum"
        );
    }

    fn smoothing_harness(
        width: usize,
    ) -> (
        std::rc::Rc<std::cell::RefCell<BackgroundWidget>>,
        egui_kittest::Harness<'static>,
    ) {
        let mut w = widget();
        w.set_parameters(BackgroundParams {
            smoothing: true,
            smoothing_width: width,
            ..Default::default()
        });
        let w = std::rc::Rc::new(std::cell::RefCell::new(w));
        let ui_w = w.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 400.0))
            .build_ui(move |ui| {
                ui_w.borrow_mut().show(ui);
            });
        h.run();
        (w, h)
    }

    /// The spin boxes in panel order: strip, SNIP, smoothing, four anchors.
    const SMOOTHING_ARROW: usize = 2;

    fn arrow<'a, S>(
        h: &'a egui_kittest::Harness<'_, S>,
        label: &'a str,
        spin: usize,
    ) -> egui_kittest::Node<'a> {
        use egui_kittest::kittest::Queryable;
        h.query_all_by_label(label)
            .nth(spin)
            .expect("spin box arrow")
    }

    /// silx's widths and anchors are `QSpinBox`es (BackgroundWidget.py):
    /// arrows, and one step per wheel notch while enabled.
    #[test]
    fn the_widths_and_anchors_are_spin_boxes() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut w = widget();
        w.set_parameters(BackgroundParams {
            strip_width: 10,
            anchors_enabled: true,
            anchors: [11, 12, 13, 14],
            ..Default::default()
        });
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(700.0, 500.0))
            .build_ui_state(
                |ui, w: &mut BackgroundWidget| {
                    w.show(ui);
                },
                w,
            );
        h.run();
        assert_eq!(h.query_all_by_label("Increase value").count(), 7);
        arrow(&h, "Increase value", 0).click();
        h.run();
        assert_eq!(h.state().parameters().strip_width, 11);
        // SNIP is disabled while Strip is chosen.
        let snip = h.state().parameters().snip_width;
        arrow(&h, "Increase value", 1).click();
        h.run();
        assert_eq!(h.state().parameters().snip_width, snip);
        arrow(&h, "Decrease value", 5).click();
        h.run();
        assert_eq!(h.state().parameters().anchors, [11, 12, 12, 14]);
        let at = {
            let spin = h
                .query_all_by_role(egui::accesskit::Role::SpinButton)
                .find(|n| n.accesskit_node().value().as_deref() == Some("14"))
                .expect("last anchor");
            let r = spin.accesskit_node().raw_bounds().unwrap();
            egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
        };
        h.hover_at(at);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, 1.0),
            modifiers: Default::default(),
            source: egui::MouseWheelSource::Wheel,
        });
        h.run();
        assert_eq!(h.state().parameters().anchors, [11, 12, 12, 15]);
    }

    fn spin_center(h: &egui_kittest::Harness<'_>) -> egui::Pos2 {
        use egui_kittest::kittest::{NodeT, Queryable};
        let spin = h
            .query_all_by_role(egui::accesskit::Role::SpinButton)
            .find(|n| n.accesskit_node().value().as_deref() == Some("3"))
            .expect("smoothing spin box");
        let r = spin.accesskit_node().raw_bounds().unwrap();
        egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
    }

    /// silx's `QSpinBox` with `setSingleStep(2)`: `setValue(8)` holds 8, one
    /// step up holds 10, and typing 12 holds 12.
    #[test]
    fn the_smoothing_width_keeps_an_even_value() {
        let (w, mut h) = smoothing_harness(8);
        assert_eq!(w.borrow().parameters().smoothing_width, 8);
        arrow(&h, "Increase value", SMOOTHING_ARROW).click();
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 10);

        let (w, mut h) = smoothing_harness(3);
        let at = spin_center(&h);
        h.hover_at(at);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        h.event(egui::Event::Text("12".into()));
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 12);
    }

    #[test]
    fn the_wheel_steps_the_smoothing_width_by_two() {
        let (w, mut h) = smoothing_harness(5);
        let at = {
            use egui_kittest::kittest::{NodeT, Queryable};
            let spin = h
                .query_all_by_role(egui::accesskit::Role::SpinButton)
                .find(|n| n.accesskit_node().value().as_deref() == Some("5"))
                .unwrap();
            let r = spin.accesskit_node().raw_bounds().unwrap();
            egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
        };
        h.hover_at(at);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, 1.0),
            modifiers: Default::default(),
            source: egui::MouseWheelSource::Wheel,
        });
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 7);
    }

    #[test]
    fn dialog_output_is_set_only_by_accept() {
        let mut d = dialog();
        d.open();
        d.widget_mut().set_parameters(BackgroundParams {
            algorithm: BackgroundAlgorithm::Snip,
            snip_width: 7,
            ..Default::default()
        });
        d.reject();
        assert!(d.output().is_none() && !d.is_open());
        d.open();
        d.accept();
        assert_eq!(d.output().unwrap().snip_width, 7);
        assert!(!d.is_open());
    }

    #[test]
    fn the_title_bar_close_button_rejects_the_dialog() {
        use egui_kittest::kittest::Queryable;
        let d = std::rc::Rc::new(std::cell::RefCell::new(dialog()));
        let result = std::rc::Rc::new(std::cell::Cell::new(None));
        d.borrow_mut().open();
        let (ui_d, ui_r) = (d.clone(), result.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 500.0))
            .build_ui(move |ui| {
                if let Some(r) = ui_d.borrow_mut().show(ui.ctx()) {
                    ui_r.set(Some(r));
                }
            });
        h.run();
        h.get_by_label("Close window").click();
        h.run();
        assert_eq!(result.get(), Some(BackgroundDialogResult::Rejected));
        assert!(!d.borrow().is_open());
    }

    /// silx `FitWidget` runs the dialog with `exec()` (FitWidget.py:497-501),
    /// so nothing under it takes a click.
    #[test]
    fn an_open_dialog_takes_every_click() {
        use egui_kittest::kittest::Queryable;
        let d = std::rc::Rc::new(std::cell::RefCell::new(dialog()));
        let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
        d.borrow_mut().open();
        let (ui_d, ui_clicks) = (d.clone(), clicks.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                // A button in the corner, clear of the dialog.
                let rect =
                    egui::Rect::from_min_size(egui::pos2(780.0, 650.0), egui::vec2(100.0, 30.0));
                if ui.put(rect, egui::Button::new("Under")).clicked() {
                    ui_clicks.set(ui_clicks.get() + 1);
                }
                ui_d.borrow_mut().show(ui.ctx());
            });
        h.run();
        h.get_by_label("Under").click();
        h.run();
        assert_eq!(clicks.get(), 0, "dialog open");
        h.get_by_label("Cancel").click();
        h.run();
        h.get_by_label("Under").click();
        h.run();
        assert_eq!(clicks.get(), 1, "dialog closed");
    }

    #[test]
    fn show_renders_headless() {
        let ctx = egui::Context::default();
        let mut d = dialog();
        let (x, y) = curve();
        d.widget_mut().set_data(x, y, Some((0.0, 59.0)));
        d.open();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(d.show(ui.ctx()).is_none());
        });
        assert!(d.is_open());
    }

    /// silx `_update` (BackgroundWidget.py): three curves in the plot's first
    /// default colours on labelled axes; only `setData` resets the zoom, and its
    /// X range is applied again after every change.
    #[test]
    fn the_preview_is_a_plot_that_keeps_the_zoom() {
        let mut w = widget();
        let (x, y) = curve();
        w.set_data(x.clone(), y.clone(), None);
        let plot = w.plot();
        let curves: Vec<_> = plot
            .get_all_curves()
            .into_iter()
            .map(|h| {
                (
                    plot.item_legend(h).unwrap(),
                    plot.curve_data(h).unwrap().color,
                )
            })
            .collect();
        let rgb = egui::Color32::from_rgb;
        assert_eq!(
            curves,
            [
                ("Input Data", rgb(31, 119, 180)),
                ("Strip Background", rgb(255, 127, 14)),
                ("SNIP Background", rgb(44, 160, 44)),
            ]
        );
        assert_eq!(plot.active_curve(), None);
        assert_eq!(plot.graph_x_label(), Some("X"));
        assert_eq!(plot.x_limits(), (0.0, 59.0));
        let (low, high) = plot.y_limits(YAxis::Left).unwrap();
        assert!(low == y[0] && high == y[30], "{low} {high}");

        let zoom = |w: &mut BackgroundWidget| w.plot_mut().set_limits(5.0, 6.0, 1.0, 2.0, None);
        let change = |w: &mut BackgroundWidget, strip_width| {
            w.set_parameters(BackgroundParams {
                strip_width,
                ..w.parameters()
            });
        };
        zoom(&mut w);
        change(&mut w, 5);
        assert_eq!(w.plot().x_limits(), (5.0, 6.0));
        assert_eq!(w.plot().y_limits(YAxis::Left), Some((1.0, 2.0)));
        assert_eq!(w.plot().get_all_curves().len(), 3);

        w.set_data(x, y.clone(), Some((20.0, 40.0)));
        assert_eq!(w.plot().x_limits(), (20.0, 40.0));
        assert_eq!(w.plot().y_limits(YAxis::Left), Some((y[0], y[30])));
        zoom(&mut w);
        change(&mut w, 6);
        assert_eq!(w.plot().x_limits(), (20.0, 40.0));
        assert_eq!(w.plot().y_limits(YAxis::Left), Some((1.0, 2.0)));
    }

    /// silx `BackgroundDialog.sizeHint`, bounded by the screen.
    #[test]
    fn the_dialog_opens_at_silx_size() {
        use egui_kittest::kittest::Queryable;
        for (screen, want) in [
            ((1600.0, 1200.0), DIALOG_SIZE),
            ((900.0, 900.0), egui::vec2(600.0, 600.0)),
        ] {
            let mut d = dialog();
            d.open();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::Vec2::from(screen))
                .build_ui(move |ui| {
                    d.show(ui.ctx());
                });
            let window = |h: &egui_kittest::Harness<'_>| {
                h.get_by_role_and_label(
                    egui::accesskit::Role::Window,
                    "Strip and Snip Configuration Window",
                )
                .rect()
            };
            h.run();
            let first = window(&h);
            // Frame and title bar come on top of the content.
            let extra = first.size() - want;
            assert!(
                (0.0..30.0).contains(&extra.x) && (0.0..60.0).contains(&extra.y),
                "{screen:?} {first:?}"
            );
            h.run_steps(5);
            assert_eq!(window(&h), first);
        }
    }

    /// silx puts a stretching spacer before OK and Cancel
    /// (BackgroundWidget.py `BackgroundDialog.__init__`).
    #[test]
    fn the_dialog_buttons_sit_at_the_right() {
        use egui_kittest::kittest::Queryable;
        let mut d = dialog();
        d.open();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                d.show(ui.ctx());
            });
        h.run();
        let (ok, cancel) = (h.get_by_label("OK").rect(), h.get_by_label("Cancel").rect());
        let anchors = h.get_by_label("Use anchors").rect();
        assert!(ok.right() < cancel.left(), "{ok:?} {cancel:?}");
        assert!(ok.left() > anchors.right(), "{ok:?} {anchors:?}");
        // Filling the row does not feed back into the window's size.
        h.run_steps(5);
        assert_eq!(h.get_by_label("Cancel").rect(), cancel);
    }

    /// silx's `QGridLayout` (9 px margins, 6 px spacing, column 1 stretched)
    /// over the plot, and 80 px `QPushButton`s flush in the dialog's corner
    /// (BackgroundWidget.py `BackgroundParamWidget`, `BackgroundDialog`).
    #[test]
    fn the_dialog_lays_out_as_silx_grid() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut d = dialog();
        d.open();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(1200.0, 900.0))
            .build_ui(move |ui| {
                d.show(ui.ctx());
            });
        h.run();
        h.run_steps(3);
        let window = h
            .get_by_role_and_label(
                egui::accesskit::Role::Window,
                "Strip and Snip Configuration Window",
            )
            .rect();
        // Inside the window's 1 px stroke.
        let client = window.shrink(1.0);
        assert_eq!(client.width(), DIALOG_SIZE.x.min(800.0), "{window:?}");
        let (ok, cancel) = (h.get_by_label("OK").rect(), h.get_by_label("Cancel").rect());
        assert_eq!(cancel.max, client.max);
        // The first row's centre is 9 px of margin and half a row down.
        let first = h.get_by_label("Background algorithm").rect().center().y;
        let height = cancel.bottom() - first + 9.0 + 12.5;
        assert!((height - 600.0).abs() <= 3.0, "{height}");
        assert_eq!(ok.size(), egui::vec2(80.0, 25.0));
        assert_eq!(cancel.left() - ok.right(), 2.0);
        let label = h
            .get_all_by_role(egui::accesskit::Role::Label)
            .find(|n| n.accesskit_node().value().as_deref() == Some("Strip Width"))
            .expect("caption")
            .rect();
        assert_eq!(label.left(), client.left() + 9.0);
        // A spin box's arrows end 1 px inside it.
        let up = |n| arrow(&h, "Increase value", n).rect().right();
        assert_eq!(up(0), client.right() - 9.0 - 6.0 - 1.0, "strip width");
        assert_eq!(up(6), client.right() - 9.0 - 1.0, "last anchor");
        let step = up(4) - up(3);
        assert!(
            (step - (up(6) - up(5))).abs() <= 1.0 && step > client.width() / 6.0,
            "{step}"
        );
    }

    /// A `QCheckBox` toggles on Space; Enter is the dialog's.
    #[test]
    fn enter_does_not_toggle_a_focused_checkbox() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let (w, mut h) = smoothing_harness(5);
        for label in ["Smoothing Width (Savitsky-Golay)", "Use anchors"] {
            let before = w.borrow().parameters();
            // The smoothing box also captions its spin box.
            h.get_by_role_and_label(Role::CheckBox, label).focus();
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert_eq!(w.borrow().parameters(), before, "{label}");
            h.key_press(egui::Key::Space);
            h.run();
            assert_ne!(w.borrow().parameters(), before, "{label}");
        }
    }

    /// `QDialog::keyPressEvent`: Escape rejects.
    /// Neither button is auto-default (BackgroundWidget.py:431-434), so Enter
    /// on a focused one presses nothing; Space still does.
    #[test]
    fn enter_does_not_press_a_focused_dialog_button() {
        use egui_kittest::kittest::Queryable;
        for button in ["OK", "Cancel"] {
            let mut d = dialog();
            d.open();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(900.0, 700.0))
                .build_ui_state(
                    |ui, d: &mut BackgroundDialog| {
                        d.show(ui.ctx());
                    },
                    d,
                );
            h.run();
            h.get_by_label(button).focus();
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.state().is_open(), "{button}");
            h.get_by_label(button).focus();
            h.run();
            h.key_press(egui::Key::Space);
            h.run();
            assert!(!h.state().is_open(), "{button}");
        }
    }

    #[test]
    fn escape_rejects_the_dialog() {
        let d = std::rc::Rc::new(std::cell::RefCell::new(dialog()));
        let result = std::rc::Rc::new(std::cell::Cell::new(None));
        d.borrow_mut().open();
        let (ui_d, ui_r) = (d.clone(), result.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                if let Some(r) = ui_d.borrow_mut().show(ui.ctx()) {
                    ui_r.set(Some(r));
                }
            });
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!(result.get(), Some(BackgroundDialogResult::Rejected));
        assert!(!d.borrow().is_open() && d.borrow().output().is_none());
    }

    /// `QDialog::exec` is application modal.
    #[test]
    fn the_open_dialog_keeps_input_from_the_other_windows() {
        let mut d = dialog();
        d.open();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui_state(
                |ui, d: &mut BackgroundDialog| {
                    d.show(ui.ctx());
                },
                d,
            );
        h.run();
        assert!(!other_window_takes_text(&h.ctx));
        h.state_mut().reject();
        h.run_steps(2);
        assert!(other_window_takes_text(&h.ctx));
    }

    /// silx's `stripIterValue` is a `QLineEdit` that emits on
    /// `editingFinished`; `getParameters` reads an empty text as 0.
    #[test]
    fn strip_iterations_is_a_line_edit_read_when_editing_ends() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, widget: &mut BackgroundWidget| {
                    widget.show(ui);
                },
                widget(),
            );
        h.run();
        let field = |h: &egui_kittest::Harness<'_, BackgroundWidget>| {
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Strip Iterations")
                .click();
        };
        for (typed, want) in [("250", 250), ("", 0)] {
            let before = h.state().parameters().strip_iterations;
            field(&h);
            h.run();
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.run();
            if typed.is_empty() {
                h.key_press(egui::Key::Backspace);
            } else {
                h.event(egui::Event::Text(typed.into()));
            }
            h.run();
            assert_eq!(h.state().parameters().strip_iterations, before, "{typed:?}");
            h.key_press(egui::Key::Tab);
            h.run();
            assert_eq!(h.state().parameters().strip_iterations, want, "{typed:?}");
        }
    }

    /// Qt draws a `QLabel`'s `QFontMetrics::height` line centred in its grid
    /// cell with the half pixel rounded up (silx's 26 px "Strip Width" row puts
    /// the 17 px line 5 px down, the 25 px "Strip Iterations" row 4).
    #[test]
    fn a_field_name_rounds_its_half_pixel_down_the_row() {
        use egui_kittest::kittest::Queryable;
        let mut parted = 0;
        for size in 10..=18 {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, widget: &mut BackgroundWidget| {
                        widget.show(ui);
                    },
                    widget(),
                );
            h.ctx.all_styles_mut(|s| {
                for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                    s.text_styles.get_mut(&style).expect("style").size = size as f32;
                }
            });
            h.run();
            let top = |label| {
                h.get_by_role_and_label(egui::accesskit::Role::Label, label)
                    .rect()
                    .top()
            };
            let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
            let line = crate::widget::qt_font_metrics::height(&h.ctx, &font);
            let (combo, spin) = (
                icons::fusion_combo_height(line, false),
                form::spin_box_height(line),
            );
            let down = |row| crate::widget::qt_font_metrics::drawn_text_offset(row, line);
            // The first row is the combo's, the second the spin box's; each name
            // sits `drawn_text_offset` down in its row, so the row whose gap is
            // odd rounds up.
            assert_eq!(
                top("Strip Width") - top("Background algorithm"),
                combo + 6.0 + down(spin) - down(combo),
                "{size} px"
            );
            parted += usize::from(down(spin) != down(combo));
        }
        assert!(parted > 0, "some size must put the two rows on either side");
    }

    /// silx's field names are plain `QLabel`s.
    #[test]
    fn the_field_names_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, widget: &mut BackgroundWidget| {
                    widget.show(ui);
                },
                widget(),
            );
        h.run();
        // The spin box takes the same name: hover the label itself.
        h.get_by_role_and_label(egui::accesskit::Role::Label, "Strip Width")
            .hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }
}
