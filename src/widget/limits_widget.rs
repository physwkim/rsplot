use crate::core::transform::YAxis;
use crate::widget::form::{Field, LineEditSpec, float_edit, float_field_value, reset_field};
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

    /// Plot limits this widget last looked at: staged values follow the plot
    /// whenever its limits move, this widget's own commits included (silx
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

    /// The limit field `salt`, keyed in the window.
    fn field_id(&self, salt: &str) -> egui::Id {
        self.win.id().with(salt)
    }

    /// Synchronize the widget state with the current plot state: silx
    /// `_plotWidgetSlot` sets all four fields (LimitsToolBar.py:95-106).
    fn sync_from_plot(&mut self, ctx: &egui::Context, plot: &Plot2D) {
        for salt in ["x_min", "x_max", "y_min", "y_max"] {
            reset_field(ctx, self.field_id(salt));
        }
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

    /// Refresh all four fields when the plot's limits moved.
    fn follow_plot(&mut self, ctx: &egui::Context, plot: &Plot2D) {
        if self.observe(Self::plot_limits(plot)) {
            self.sync_from_plot(ctx, plot);
        }
    }

    /// Show the Limits window.
    pub fn show(&mut self, ctx: &egui::Context, plot: &mut Plot2D) {
        self.follow_plot(ctx, plot);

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
                crate::widget::palette::qwidget_defaults(ui);
                crate::widget::form::group(ui, |ui| {
                    ui.heading("X Axis");
                    ui.horizontal(|ui| {
                        ui.label("Min:");
                        apply_x |= limit_edit(ui, self.field_id("x_min"), &mut self.x_min);
                        ui.label("Max:");
                        apply_x |= limit_edit(ui, self.field_id("x_max"), &mut self.x_max);
                    });
                    if ui.checkbox(&mut self.x_log, "Log Scale").changed() {
                        plot.set_graph_x_log(self.x_log);
                    }
                });

                crate::widget::form::group(ui, |ui| {
                    ui.heading("Y Axis");
                    ui.horizontal(|ui| {
                        ui.label("Min:");
                        apply_y |= limit_edit(ui, self.field_id("y_min"), &mut self.y_min);
                        ui.label("Max:");
                        apply_y |= limit_edit(ui, self.field_id("y_max"), &mut self.y_max);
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
                        self.sync_from_plot(ui.ctx(), plot);
                    }
                });
            },
        );

        self.win.apply_signals(&signals, &mut self.open);

        if apply_x || apply_y {
            self.apply(ctx, plot, apply_x, apply_y);
        }
    }

    /// Push the edited axes' limits to the plot, each pair read from its two
    /// fields' text (silx `_xFloatEditChanged`, LimitsToolBar.py:108-122).
    fn apply(&mut self, ctx: &egui::Context, plot: &mut Plot2D, x: bool, y: bool) {
        let win = self.win.id();
        let read = |salt: &str, staged: f64| float_field_value(ctx, win.with(salt), staged);
        if x {
            self.x_min = read("x_min", self.x_min);
            self.x_max = read("x_max", self.x_max);
            plot.set_graph_x_limits(self.x_min, self.x_max);
        }
        if y {
            self.y_min = read("y_min", self.y_min);
            self.y_max = read("y_max", self.y_max);
            plot.set_graph_y_limits(self.y_min, self.y_max, YAxis::Left);
        }
        // `Axis.setLimits` emits `limitsChanged` only when its checked limits
        // differ (items/axis.py:123-135); the fields then show the plot's.
        self.follow_plot(ctx, plot);
    }
}

/// silx `FloatEdit(self, limit)` (LimitsToolBar.py:76-92): shows the staged
/// `limit` and stores the value committed on `editingFinished`; `true` then.
fn limit_edit(ui: &mut egui::Ui, id: egui::Id, limit: &mut f64) -> bool {
    let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
    let (_, Some(value)) = float_edit(ui, id, *limit, spec, Field::LineEdit) else {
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
        w.apply(&egui::Context::default(), &mut plot, true, false);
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
        w.apply(&egui::Context::default(), &mut plot, false, true);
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

    /// silx `_xFloatEditChanged` swaps a reversed pair and `setLimits`
    /// widens an empty one (`checkAxisLimits`); `_plotWidgetSlot` then shows
    /// the limits the plot took, not the typed ones.
    #[test]
    fn limit_fields_show_the_limits_the_plot_applied() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = fields_harness();
        type_into(&mut h, 0, "12");
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        assert_eq!(h.state().1.get_graph_x_limits(), (10.0, 12.0));
        assert_eq!((shown(&h, 0), shown(&h, 1)), ("10".into(), "12".into()));
        type_into(&mut h, 2, "10");
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        let (lo, hi) = h.state().1.get_graph_y_limits(YAxis::Left).unwrap();
        assert_eq!((h.state().0.y_min, h.state().0.y_max), (lo, hi));
        assert_eq!((shown(&h, 2), shown(&h, 3)), ("9".into(), "11".into()));
    }

    /// `QDoubleValidator` undoes a letter, and holds `-` as Intermediate:
    /// Enter and focus leaving set nothing, and the field keeps `-`. The
    /// next `_xFloatEditChanged` reads it as 0, which the field then shows.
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
        assert_eq!(shown(&h, 1), "-");
        assert_eq!(h.state().1.get_graph_x_limits(), (0.0, 10.0));
        type_into(&mut h, 0, "2");
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        assert_eq!(h.state().1.get_graph_x_limits(), (0.0, 2.0));
        assert_eq!((shown(&h, 0), shown(&h, 1)), ("0".into(), "2".into()));
    }

    /// `_plotWidgetSlot`'s `setValue` marks each field edited, so focus
    /// passing through one, untyped, runs `_xFloatEditChanged` on its `%g`
    /// text (qlineedit_p.cpp:262-266, qlineedit.cpp:1870).
    #[test]
    fn focus_passing_through_a_set_field_applies_its_text() {
        use crate::widget::form::line_edit_keys::{focus, shown};
        let mut h = fields_harness();
        h.state_mut().1.set_graph_x_limits(1234567.0, 3e6);
        h.run();
        assert_eq!(shown(&h, 0), "1.23457e+06");
        focus(&mut h, 0);
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(h.state().1.get_graph_x_limits(), (1234570.0, 3e6));
        assert_eq!(shown(&h, 0), "1.23457e+06");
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
