//! The fit window follows silx `FitAction` (actions/fit.py): it owns no plot
//! of its own; the fit result is the "Fit <legend>" curve on the fitted plot.

use rsplot::FitWidget;

#[test]
fn fit_widget_is_built_without_a_plot_or_gpu() {
    let mut fit = FitWidget::new(1);
    fit.set_data(&[0.0, 1.0, 2.0, 3.0], &[1.0, 3.0, 5.0, 7.0]);
    assert!(fit.x_data().is_some());
}
