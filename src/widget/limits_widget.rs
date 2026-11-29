use crate::core::transform::YAxis;
use crate::widget::form::{DoubleValidator, LineEditSpec, committed_line_edit, float_edit_text};
use crate::widget::high_level::Plot2D;

/// A widget for interactively setting the plot limits, scaling, and grid options.
pub struct LimitsWidget {
    win: crate::widget::detached::DetachedWindow,
    pub open: bool,

    // Staged limits: a committed field updates its own, and the edited axis
    // is then applied to the plot.
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,

    // Options
    x_log: bool,
    y_log: bool,
    grid: bool,

    /// Plot limits at the last frame this widget looked: staged values follow
    /// the plot whenever it moves for another reason (silx
    /// `LimitsToolBar._plotWidgetSlot` on `limitsChanged`).
    seen: Option<PlotLimits>,
}

type PlotLimits = ((f64, f64), Option<(f64, f64)>);

impl Default for LimitsWidget {
    fn default() -> Self {
        Self {
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::new("limits_widget"),
                egui::vec2(300.0, 360.0),
            ),
            open: false,
            x_min: 0.0,
            x_max: 1.0,
            y_min: 0.0,
            y_max: 1.0,
            x_log: false,
            y_log: false,
            grid: true,
            seen: None,
        }
    }
}

impl LimitsWidget {
    /// Create a new LimitsWidget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronize the widget state with the current plot state.
    fn sync_from_plot(&mut self, plot: &Plot2D) {
        let (x_min, x_max) = plot.get_graph_x_limits();
        self.x_min = x_min;
        self.x_max = x_max;

        if let Some((y_min, y_max)) = plot.get_graph_y_limits(YAxis::Left) {
            self.y_min = y_min;
            self.y_max = y_max;
        }

        // Note: PlotWidget doesn't easily expose is_x_log getter directly in high_level yet,
        // but it could. For now, we assume this widget drives the settings, or we
        // just let the user toggle it. If they toggle it here, it pushes to plot.
    }

    fn plot_limits(plot: &Plot2D) -> PlotLimits {
        (
            plot.get_graph_x_limits(),
            plot.get_graph_y_limits(YAxis::Left),
        )
    }

    /// Record the plot's current limits; `true` when they differ from the ones
    /// last recorded (first call included), i.e. the staged values are stale.
    fn observe(&mut self, current: PlotLimits) -> bool {
        self.seen.replace(current) != Some(current)
    }

    /// Show the Limits window.
    pub fn show(&mut self, ctx: &egui::Context, plot: &mut Plot2D) {
        if self.observe(Self::plot_limits(plot)) {
            self.sync_from_plot(plot);
        }

        if !self.open {
            return;
        }
        let (mut apply_x, mut apply_y) = (false, false);
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();

        let signals = crate::widget::detached::show_detached(
            ctx,
            id,
            "Axis & Limits Settings",
            size,
            pos,
            |ui| {
                crate::widget::form::group(ui, |ui| {
                    ui.heading("X Axis");
                    ui.horizontal(|ui| {
                        ui.label("Min:");
                        apply_x |= limit_edit(ui, "x_min", &mut self.x_min);
                        ui.label("Max:");
                        apply_x |= limit_edit(ui, "x_max", &mut self.x_max);
                    });
                    if ui.checkbox(&mut self.x_log, "Log Scale").changed() {
                        plot.set_graph_x_log(self.x_log);
                    }
                });

                crate::widget::form::group(ui, |ui| {
                    ui.heading("Y Axis");
                    ui.horizontal(|ui| {
                        ui.label("Min:");
                        apply_y |= limit_edit(ui, "y_min", &mut self.y_min);
                        ui.label("Max:");
                        apply_y |= limit_edit(ui, "y_max", &mut self.y_max);
                    });
                    if ui.checkbox(&mut self.y_log, "Log Scale").changed() {
                        plot.set_graph_y_log(self.y_log);
                    }
                });

                ui.separator();

                if ui.checkbox(&mut self.grid, "Show Grid").changed() {
                    // Match silx's GridAction gridMode="both": grid on = major +
                    // minor (see high_level.rs toolbar grid button).
                    plot.set_graph_grid_mode(if self.grid {
                        crate::core::plot::GraphGrid::MajorAndMinor
                    } else {
                        crate::core::plot::GraphGrid::None
                    });
                }

                ui.horizontal(|ui| {
                    if ui.button("Sync from Plot").clicked() {
                        self.sync_from_plot(plot);
                    }
                });
            },
        );

        self.win.apply_signals(&signals, &mut self.open);

        if apply_x || apply_y {
            self.apply(plot, apply_x, apply_y);
        }
    }

    /// Push the staged limits of the edited axes to the plot.
    fn apply(&mut self, plot: &mut Plot2D, x: bool, y: bool) {
        if x {
            plot.set_graph_x_limits(self.x_min, self.x_max);
        }
        if y {
            plot.set_graph_y_limits(self.y_min, self.y_max, YAxis::Left);
        }
        // Our own change is not an external one: keep the staged values.
        self.seen = Some(Self::plot_limits(plot));
    }
}

/// silx `FloatEdit(self, limit)` (LimitsToolBar.py:76-92): shows the staged
/// `limit` and stores the value committed on `editingFinished`; `true` then.
fn limit_edit(ui: &mut egui::Ui, id: &str, limit: &mut f64) -> bool {
    let id = ui.make_persistent_id(id);
    let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
    let text = float_edit_text(*limit);
    let (_, committed) = committed_line_edit(ui, id, &text, &DoubleValidator::UNBOUNDED, spec);
    let Some((_, value)) = committed else {
        return false;
    };
    *limit = value;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: PlotLimits = ((0.0, 1.0), Some((0.0, 1.0)));
    const B: PlotLimits = ((2.0, 3.0), Some((0.0, 1.0)));

    fn plot() -> Plot2D {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = Plot2D::new(&rs, 0);
        plot.set_graph_x_limits(0.0, 10.0);
        plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
        plot
    }

    /// silx `_xFloatEditChanged` sets the X limits only: a Y field the user
    /// has not committed does not reach the plot.
    #[test]
    fn applying_the_x_edit_leaves_the_y_limits_alone() {
        let mut plot = plot();
        let mut w = LimitsWidget::new();
        w.x_min = 2.0;
        w.x_max = 4.0;
        w.y_min = 5.0;
        w.y_max = 6.0;
        w.apply(&mut plot, true, false);
        assert_eq!(plot.get_graph_x_limits(), (2.0, 4.0));
        assert_eq!(plot.get_graph_y_limits(YAxis::Left), Some((0.0, 10.0)));
    }

    /// silx swaps a reversed pair before `setLimits`.
    #[test]
    fn a_reversed_pair_is_applied_ordered() {
        let mut plot = plot();
        let mut w = LimitsWidget::new();
        w.y_min = 8.0;
        w.y_max = 3.0;
        w.apply(&mut plot, false, true);
        assert_eq!(plot.get_graph_y_limits(YAxis::Left), Some((3.0, 8.0)));
    }

    /// The open widget over [`plot`].
    fn fields_harness() -> egui_kittest::Harness<'static, (LimitsWidget, Plot2D)> {
        let mut w = LimitsWidget::new();
        w.open = true;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, (w, plot): &mut (LimitsWidget, Plot2D)| w.show(ui.ctx(), plot),
            (w, plot()),
        );
        h.run();
        h
    }

    /// silx `_xFloatEditChanged` and `_yFloatEditChanged` set the limits on
    /// each field's `editingFinished`, by Enter or by focus leaving.
    #[test]
    fn limit_fields_commit_typed_values() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = fields_harness();
        type_into(&mut h, 0, "2");
        assert_eq!(h.state().1.get_graph_x_limits(), (0.0, 10.0));
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().1.get_graph_x_limits(), (2.0, 10.0));
        type_into(&mut h, 3, "1e3");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        let (w, plot) = h.state();
        assert_eq!((w.x_min, w.y_max), (2.0, 1000.0));
        assert_eq!(plot.get_graph_y_limits(YAxis::Left), Some((0.0, 1000.0)));
        assert_eq!(shown(&h, 3), "1,000");
    }

    /// `QDoubleValidator` undoes a letter, and holds `-` as Intermediate:
    /// Enter sets nothing and focus leaving shows the staged limit again.
    #[test]
    fn limit_field_rejects_an_invalid_entry() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = fields_harness();
        type_into(&mut h, 1, "x");
        assert_eq!(shown(&h, 1), "10");
        type_into(&mut h, 1, "-");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(shown(&h, 1), "-");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(shown(&h, 1), "10");
        assert_eq!(h.state().0.x_max, 10.0);
        assert_eq!(h.state().1.get_graph_x_limits(), (0.0, 10.0));
    }

    #[test]
    fn staged_values_are_refreshed_only_when_the_plot_limits_move() {
        let mut w = LimitsWidget::new();
        assert!(w.observe(A), "first look syncs");
        assert!(!w.observe(A), "unchanged plot keeps the user's edits");
        assert!(w.observe(B), "a pan or zoom elsewhere refreshes the fields");
        assert!(!w.observe(B));
    }
}
