//! Strip/SNIP background configuration (silx `gui/fit/BackgroundWidget.py`).

use crate::core::background::{
    BackgroundAlgorithm, BackgroundCurves, BackgroundParams, compute_backgrounds,
};
use crate::widget::fit_widget::{qt_spin_box, step_by_one, step_by_two};
use crate::widget::form::{IntValidator, LineEditSpec, committed_line_edit};
use crate::widget::palette::FusionEnabled;
use crate::widget::print_dialog::escape_rejects;

const STRIP_WIDTH_RANGE: (usize, usize) = (1, 100);
const SNIP_WIDTH_RANGE: (usize, usize) = (0, 300);
/// silx sets only the minimum; 99 is `QSpinBox`'s default maximum.
const SMOOTHING_WIDTH_RANGE: (usize, usize) = (3, 99);
const ANCHOR_MAX: u32 = 16384 * 4;

/// A `QSpinBox` of the panel: [`qt_spin_box`], plus one `step` per wheel
/// notch (`QAbstractSpinBox::wheelEvent`).
fn wheel_spin_box<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    step: fn(T, bool) -> T,
    caption: egui::Id,
) {
    let spin = qt_spin_box(ui, value, range.clone(), step, caption, "");
    if !ui.is_enabled() || !spin.contains_pointer() {
        return;
    }
    // Raw wheel events: one notch is one step, however egui smooths it.
    let notches: Vec<bool> = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => Some(delta.y > 0.0),
                _ => None,
            })
            .collect()
    });
    for up in notches {
        let to = step(*value, up).to_f64();
        *value = T::from_f64(to.clamp(range.start().to_f64(), range.end().to_f64()));
    }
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

/// Parameter panel plus a live preview of the strip and SNIP backgrounds
/// (silx `BackgroundWidget`).
#[derive(Default)]
pub struct BackgroundWidget {
    params: BackgroundParams,
    data: Option<(Vec<f64>, Vec<f64>)>,
    xlimits: Option<(f64, f64)>,
    curves: Option<BackgroundCurves>,
}

impl BackgroundWidget {
    pub fn new() -> Self {
        Self::default()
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
        self.update();
    }

    /// silx `setData(x, y, xmin, xmax)`; `xlimits` is the X range to display.
    pub fn set_data(&mut self, x: Vec<f64>, y: Vec<f64>, xlimits: Option<(f64, f64)>) {
        self.data = Some((x, y));
        self.xlimits = xlimits;
        self.update();
    }

    pub fn curves(&self) -> Option<&BackgroundCurves> {
        self.curves.as_ref()
    }

    /// The X range `set_data` was given to display.
    pub fn xlimits(&self) -> Option<(f64, f64)> {
        self.xlimits
    }

    fn update(&mut self) {
        self.curves = self
            .data
            .as_ref()
            .map(|(x, y)| compute_backgrounds(x, y, &self.params));
    }

    /// Draw the panel and preview; returns whether a parameter changed.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        ui.scope(|ui| self.content(ui)).inner
    }

    fn content(&mut self, ui: &mut egui::Ui) -> bool {
        crate::widget::palette::qwidget_defaults(ui);
        let mut p = self.params;
        egui::Grid::new("background_params").show(ui, |ui| {
            ui.label("Background algorithm");
            egui::ComboBox::from_id_salt("background_algorithm")
                .selected_text(match p.algorithm {
                    BackgroundAlgorithm::Strip => "Strip",
                    BackgroundAlgorithm::Snip => "Snip",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut p.algorithm, BackgroundAlgorithm::Strip, "Strip");
                    ui.selectable_value(&mut p.algorithm, BackgroundAlgorithm::Snip, "Snip");
                });
            ui.end_row();
            let strip = p.algorithm == BackgroundAlgorithm::Strip;
            let caption = ui.label("Strip Width").id;
            ui.fusion_enabled_ui(strip, |ui| {
                wheel_spin_box(
                    ui,
                    &mut p.strip_width,
                    STRIP_WIDTH_RANGE.0..=STRIP_WIDTH_RANGE.1,
                    step_by_one,
                    caption,
                );
            });
            ui.end_row();
            let caption = ui.label("Strip Iterations").id;
            ui.fusion_enabled_ui(strip, |ui| {
                strip_iterations_edit(ui, &mut p.strip_iterations, caption);
            });
            ui.end_row();
            let caption = ui.label("Snip Width").id;
            ui.fusion_enabled_ui(!strip, |ui| {
                wheel_spin_box(
                    ui,
                    &mut p.snip_width,
                    SNIP_WIDTH_RANGE.0..=SNIP_WIDTH_RANGE.1,
                    step_by_one,
                    caption,
                );
            });
            ui.end_row();
            let caption = ui
                .checkbox(&mut p.smoothing, "Smoothing Width (Savitsky-Golay)")
                .id;
            ui.fusion_enabled_ui(p.smoothing, |ui| {
                wheel_spin_box(
                    ui,
                    &mut p.smoothing_width,
                    SMOOTHING_WIDTH_RANGE.0..=SMOOTHING_WIDTH_RANGE.1,
                    step_by_two,
                    caption,
                );
            });
            ui.end_row();
        });
        ui.horizontal(|ui| {
            // silx's `anchorsLayout.setSpacing(2)`.
            ui.spacing_mut().item_spacing.x = 2.0;
            let flag = ui
                .checkbox(&mut p.anchors_enabled, "Use anchors")
                .on_hover_text("Define X coordinates of points that must remain fixed");
            for (i, anchor) in p.anchors.iter_mut().enumerate() {
                // The spin box's ids and accessible name need a node of its own.
                let rect = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO);
                let name = ui.interact(rect, flag.id.with(i), egui::Sense::hover());
                name.widget_info(|| {
                    let text = format!("Anchor {}", i + 1);
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text)
                });
                ui.fusion_enabled_ui(p.anchors_enabled, |ui| {
                    wheel_spin_box(ui, anchor, 0..=ANCHOR_MAX, step_by_one, name.id);
                });
            }
        });
        let changed = p != self.params;
        if changed {
            self.set_parameters(p);
        }
        self.preview(ui);
        changed
    }

    /// Input data, strip and SNIP curves in the plot's default colour order
    /// (silx `DEFAULT_PLOT_CURVE_COLORS`), on a shared auto range.
    fn preview(&self, ui: &mut egui::Ui) {
        let size = egui::vec2(ui.available_width().max(200.0), 220.0);
        let (resp, painter) = ui.allocate_painter(size, egui::Sense::hover());
        painter.rect_filled(resp.rect, 0.0, egui::Color32::WHITE);
        let (Some((x, y)), Some(c)) = (&self.data, &self.curves) else {
            return;
        };
        let (x0, x1) = self.xlimits.unwrap_or_else(|| {
            (
                x.iter().copied().fold(f64::INFINITY, f64::min),
                x.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            )
        });
        let all = y
            .iter()
            .chain(&c.strip)
            .chain(&c.snip)
            .copied()
            .filter(|v| v.is_finite());
        let (y0, y1) = all.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(v), b.max(v))
        });
        if x1.partial_cmp(&x0) != Some(std::cmp::Ordering::Greater)
            || y1.is_nan()
            || y0.is_nan()
            || y1 < y0
        {
            return;
        }
        let ys = if y1 > y0 { y1 - y0 } else { 1.0 };
        let r = resp.rect.shrink(4.0);
        let map = |xv: f64, yv: f64| {
            egui::pos2(
                r.left() + ((xv - x0) / (x1 - x0)) as f32 * r.width(),
                r.bottom() - ((yv - y0) / ys) as f32 * r.height(),
            )
        };
        for (curve, color) in [
            (y, egui::Color32::from_rgb(31, 119, 180)),
            (&c.strip, egui::Color32::from_rgb(255, 127, 14)),
            (&c.snip, egui::Color32::from_rgb(44, 160, 44)),
        ] {
            let pts: Vec<egui::Pos2> = x.iter().zip(curve).map(|(&a, &b)| map(a, b)).collect();
            for run in pts.split(|p| !p.is_finite()) {
                painter.add(egui::Shape::line(
                    run.to_vec(),
                    egui::Stroke::new(1.0, color),
                ));
            }
        }
    }
}

/// `QDialog::exec`: while `dialog` is open, nothing under it takes input.
pub(crate) fn make_modal(ctx: &egui::Context, dialog: &egui::Response) {
    let screen = ctx.content_rect();
    // egui's modal layer only holds keyboard focus back; clicks need a widget
    // over what is underneath.
    let shield = egui::Area::new(dialog.layer_id.id.with("modal_shield"))
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
        })
        .response
        .layer_id;
    ctx.set_sublayer(shield, dialog.layer_id);
    ctx.move_to_top(shield);
    ctx.memory_mut(|memory| memory.set_modal_layer(shield));
}

/// Modal dialog around [`BackgroundWidget`] (silx `BackgroundDialog`).
#[derive(Default)]
pub struct BackgroundDialog {
    widget: BackgroundWidget,
    open: bool,
    output: Option<BackgroundParams>,
}

/// How a [`BackgroundDialog`] was closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundDialogResult {
    Accepted(BackgroundParams),
    Rejected,
}

impl BackgroundDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn widget(&self) -> &BackgroundWidget {
        &self.widget
    }

    pub fn widget_mut(&mut self) -> &mut BackgroundWidget {
        &mut self.widget
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Parameters of the last accepted run (silx `output`).
    pub fn output(&self) -> Option<BackgroundParams> {
        self.output
    }

    pub fn accept(&mut self) {
        self.output = Some(self.widget.parameters());
        self.open = false;
    }

    pub fn reject(&mut self) {
        self.open = false;
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<BackgroundDialogResult> {
        if !self.open {
            return None;
        }
        let mut result = None;
        let mut open = true;
        let window = egui::Window::new("Strip and Snip Configuration Window")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                // Before the contents, as `escape_rejects` asks.
                if escape_rejects(ui) {
                    result = Some(false);
                }
                self.widget.show(ui);
                // Sized to one row, so the right-to-left layout takes no
                // height from the window.
                let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    if ui.button("Cancel").clicked() {
                        result = Some(false);
                    }
                    if ui.button("OK").clicked() {
                        result = Some(true);
                    }
                });
            });
        if let Some(window) = window {
            make_modal(ctx, &window.response);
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
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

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
        let mut w = BackgroundWidget::new();
        assert!(w.curves().is_none());
        let (x, y) = curve();
        w.set_data(x, y, None);
        assert_eq!(w.curves().unwrap().strip.len(), 60);
    }

    #[test]
    fn set_parameters_recomputes_the_preview() {
        let mut w = BackgroundWidget::new();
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
        let mut w = BackgroundWidget::new();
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
        let mut w = BackgroundWidget::new();
        w.set_parameters(BackgroundParams {
            smoothing: true,
            smoothing_width: width,
            ..Default::default()
        });
        let w = std::rc::Rc::new(std::cell::RefCell::new(w));
        let ui_w = w.clone();
        let mut h = egui_kittest::Harness::builder()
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
        let mut w = BackgroundWidget::new();
        w.set_parameters(BackgroundParams {
            strip_width: 10,
            anchors_enabled: true,
            anchors: [11, 12, 13, 14],
            ..Default::default()
        });
        let mut h = egui_kittest::Harness::builder()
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
        });
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 7);
    }

    #[test]
    fn dialog_output_is_set_only_by_accept() {
        let mut d = BackgroundDialog::new();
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
        let d = std::rc::Rc::new(std::cell::RefCell::new(BackgroundDialog::new()));
        let result = std::rc::Rc::new(std::cell::Cell::new(None));
        d.borrow_mut().open();
        let (ui_d, ui_r) = (d.clone(), result.clone());
        let mut h = egui_kittest::Harness::builder()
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
        let d = std::rc::Rc::new(std::cell::RefCell::new(BackgroundDialog::new()));
        let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
        d.borrow_mut().open();
        let (ui_d, ui_clicks) = (d.clone(), clicks.clone());
        let mut h = egui_kittest::Harness::builder()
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
        let mut d = BackgroundDialog::new();
        let (x, y) = curve();
        d.widget_mut().set_data(x, y, Some((0.0, 59.0)));
        d.open();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(d.show(ui.ctx()).is_none());
        });
        assert!(d.is_open());
    }

    /// silx adds the three curves with the plot's first three default colours,
    /// and a curve breaks at a sample that is not finite.
    #[test]
    fn the_preview_curves_take_the_plot_colours_and_break_at_gaps() {
        let mut w = BackgroundWidget::new();
        let (x, mut y) = curve();
        y[20] = f64::NAN;
        w.set_data(x, y, None);
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show(ui);
        });
        let lines: Vec<(egui::Color32, usize)> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Path(p) => match p.stroke.color {
                    egui::epaint::ColorMode::Solid(c) if p.points.len() > 4 => {
                        assert!(p.points.iter().all(|q| q.is_finite()), "{c:?}");
                        Some((c, p.points.len()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let of = |r, g, b| {
            lines
                .iter()
                .filter(|l| l.0 == egui::Color32::from_rgb(r, g, b))
                .map(|l| l.1)
                .collect::<Vec<_>>()
        };
        // Zero iterations and width: all three curves are the data.
        assert_eq!(of(31, 119, 180), [20, 39]);
        assert_eq!(of(255, 127, 14), [20, 39]);
        assert_eq!(of(44, 160, 44), [20, 39]);
    }

    /// silx puts a stretching spacer before OK and Cancel
    /// (BackgroundWidget.py `BackgroundDialog.__init__`).
    #[test]
    fn the_dialog_buttons_sit_at_the_right() {
        use egui_kittest::kittest::Queryable;
        let mut d = BackgroundDialog::new();
        d.open();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                d.show(ui.ctx());
            });
        h.run();
        let (ok, cancel) = (h.get_by_label("OK").rect(), h.get_by_label("Cancel").rect());
        let label = h.get_by_label("Strip Width").rect();
        let anchors = h.get_by_label("Use anchors").rect();
        assert!(ok.right() < cancel.left(), "{ok:?} {cancel:?}");
        assert!(
            ok.left() > anchors.right().max(label.right()),
            "{ok:?} {anchors:?}"
        );
        // Filling the row does not feed back into the window's size.
        h.run_steps(5);
        assert_eq!(h.get_by_label("Cancel").rect(), cancel);
    }

    /// `QDialog::keyPressEvent`: Escape rejects.
    #[test]
    fn escape_rejects_the_dialog() {
        let d = std::rc::Rc::new(std::cell::RefCell::new(BackgroundDialog::new()));
        let result = std::rc::Rc::new(std::cell::Cell::new(None));
        d.borrow_mut().open();
        let (ui_d, ui_r) = (d.clone(), result.clone());
        let mut h = egui_kittest::Harness::builder()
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

    /// silx's `stripIterValue` is a `QLineEdit` that emits on
    /// `editingFinished`; `getParameters` reads an empty text as 0.
    #[test]
    fn strip_iterations_is_a_line_edit_read_when_editing_ends() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, widget: &mut BackgroundWidget| {
                widget.show(ui);
            },
            BackgroundWidget::new(),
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

    /// silx's field names are plain `QLabel`s.
    #[test]
    fn the_field_names_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, widget: &mut BackgroundWidget| {
                widget.show(ui);
            },
            BackgroundWidget::new(),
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
