//! The fit window follows silx `FitAction` (actions/fit.py): it owns no plot
//! of its own; the fit result is the "Fit <legend>" curve on the fitted plot.

use rsplot::FitWidget;

#[test]
fn fit_widget_is_built_without_a_plot_or_gpu() {
    let mut fit = FitWidget::new(1);
    fit.set_data(&[0.0, 1.0, 2.0, 3.0], &[1.0, 3.0, 5.0, 7.0]);
    assert!(fit.x_data().is_some());
}

mod titled {
    use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
    use rsplot::Plot1D;
    use rsplot::egui::Color32;
    use rsplot::egui_wgpu::RendererOptions;

    #[test]
    fn fit_window_title_names_the_curve_and_the_plot_x_range() {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        let mut plot = Plot1D::new(&rs, 0);
        let x: Vec<f64> = (0..=100).map(f64::from).collect();
        let y: Vec<f64> = x.iter().map(|&x| 2.0 * x + 1.0).collect();
        plot.add_curve_with_legend(&x, &y, Color32::BLUE, "line");
        plot.set_graph_x_limits(20.0, 40.0);
        plot.set_fit_open(true);
        assert_eq!(
            plot.fit_widget().title(),
            "Fitting line on x range 20.000000-40.000000"
        );
    }
}
