//! Strip/SNIP background configuration (silx `gui/fit/BackgroundWidget.py`).

use crate::core::background::{
    BackgroundAlgorithm, BackgroundCurves, BackgroundParams, compute_backgrounds,
};

const STRIP_WIDTH_RANGE: (usize, usize) = (1, 100);
const SNIP_WIDTH_RANGE: (usize, usize) = (0, 300);
const SMOOTHING_WIDTH_MIN: usize = 3;
/// `QSpinBox` default maximum; silx sets only the minimum.
const SMOOTHING_WIDTH_MAX: usize = 99;
const ANCHOR_MAX: u32 = 16384 * 4;

/// One press of the smoothing `QSpinBox` arrow (`setSingleStep(2)`).
fn step_smoothing_width(width: usize, direction: i32) -> usize {
    width
        .saturating_add_signed(2 * direction as isize)
        .clamp(SMOOTHING_WIDTH_MIN, SMOOTHING_WIDTH_MAX)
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
                .clamp(SMOOTHING_WIDTH_MIN, SMOOTHING_WIDTH_MAX),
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
            ui.label("Strip Width");
            ui.add_enabled(
                strip,
                egui::DragValue::new(&mut p.strip_width)
                    .range(STRIP_WIDTH_RANGE.0..=STRIP_WIDTH_RANGE.1),
            );
            ui.end_row();
            ui.label("Strip Iterations");
            ui.add_enabled(
                strip,
                egui::DragValue::new(&mut p.strip_iterations).range(0..=u32::MAX as usize),
            );
            ui.end_row();
            ui.label("Snip Width");
            ui.add_enabled(
                !strip,
                egui::DragValue::new(&mut p.snip_width)
                    .range(SNIP_WIDTH_RANGE.0..=SNIP_WIDTH_RANGE.1),
            );
            ui.end_row();
            ui.checkbox(&mut p.smoothing, "Smoothing Width (Savitsky-Golay)");
            ui.add_enabled_ui(p.smoothing, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut p.smoothing_width)
                            .range(SMOOTHING_WIDTH_MIN..=SMOOTHING_WIDTH_MAX),
                    );
                    // The QSpinBox arrows: singleStep 2.
                    if ui.small_button("−").clicked() {
                        p.smoothing_width = step_smoothing_width(p.smoothing_width, -1);
                    }
                    if ui.small_button("+").clicked() {
                        p.smoothing_width = step_smoothing_width(p.smoothing_width, 1);
                    }
                });
            });
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut p.anchors_enabled, "Use anchors")
                .on_hover_text("Define X coordinates of points that must remain fixed");
            for a in &mut p.anchors {
                ui.add_enabled(
                    p.anchors_enabled,
                    egui::DragValue::new(a).range(0..=ANCHOR_MAX),
                );
            }
        });
        let changed = p != self.params;
        if changed {
            self.set_parameters(p);
        }
        self.preview(ui);
        changed
    }

    /// Input data, strip (red) and SNIP (blue) curves on a shared auto range.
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
            (y, egui::Color32::BLACK),
            (&c.strip, egui::Color32::from_rgb(200, 0, 0)),
            (&c.snip, egui::Color32::from_rgb(0, 0, 200)),
        ] {
            let pts: Vec<egui::Pos2> = x.iter().zip(curve).map(|(&a, &b)| map(a, b)).collect();
            painter.add(egui::Shape::line(pts, egui::Stroke::new(1.0, color)));
        }
    }
}

/// Modal-style dialog around [`BackgroundWidget`] (silx `BackgroundDialog`).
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
        egui::Window::new("Strip and Snip Configuration Window")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                self.widget.show(ui);
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        result = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        result = Some(false);
                    }
                });
            });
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
        use egui_kittest::kittest::Queryable;
        let mut w = BackgroundWidget::new();
        w.set_parameters(BackgroundParams {
            smoothing: true,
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
        h.get_by_label("+").click();
        h.run();
        assert_eq!(w.borrow().parameters().smoothing_width, 5);
        h.get_by_label("−").click();
        h.run();
        h.get_by_label("−").click();
        h.run();
        assert_eq!(
            w.borrow().parameters().smoothing_width,
            3,
            "stops at the minimum"
        );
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
}
