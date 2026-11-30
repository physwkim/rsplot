//! The fit window follows silx `FitAction` (actions/fit.py): it owns no plot
//! of its own; the fit result is the "Fit <legend>" curve on the fitted plot.

fn new_fit() -> rsplot::FitWidget {
    let rs = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        rsplot::egui_wgpu::RendererOptions::default(),
    );
    rsplot::install(&rs);
    rsplot::FitWidget::new(&rs, 1)
}

#[test]
fn fit_widget_takes_data_before_it_is_shown() {
    let mut fit = new_fit();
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

mod layout {
    use super::new_fit;
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};

    fn window() -> egui_kittest::Harness<'static> {
        let mut fit = new_fit();
        fit.set_data(&[0.0, 1.0, 2.0, 3.0], &[1.0, 3.0, 5.0, 7.0]);
        fit.set_open(true);
        let fit = Rc::new(RefCell::new(fit));
        let mut h = egui_kittest::Harness::builder()
            .with_size(rsplot::egui::vec2(700.0, 900.0))
            .build_ui(move |ui| fit.borrow_mut().show(ui.ctx()));
        h.run();
        h
    }

    #[test]
    fn the_fit_tab_lists_the_default_gaussians_parameters_before_any_estimate() {
        let h = window();
        assert!(h.query_by_label("Fit").is_some(), "the Fit tab");
        for name in ["Height1", "Position1", "FWHM1"] {
            assert!(h.query_by_label(name).is_some(), "{name}");
        }
        assert!(h.query_by_label("Fit range").is_none());
    }

    #[test]
    fn weighted_fit_sits_right_of_the_configure_buttons() {
        let h = window();
        let configure_right = h
            .query_all_by_label("Configure")
            .map(|n| n.rect().max.x)
            .fold(f32::MIN, f32::max);
        let weighted = h.get_by_label("Weighted fit").rect();
        assert!(weighted.min.x >= configure_right, "{weighted:?}");
    }

    #[test]
    fn status_and_reduced_chisq_are_fields() {
        let h = window();
        assert!(
            h.query_all_by_value("Ready").next().is_some(),
            "Status field"
        );
        assert_eq!(
            // The table's estimation cells are text inputs holding numbers.
            h.query_all_by_role(rsplot::egui::accesskit::Role::TextInput)
                .filter(|n| n.value().is_none_or(|v| v.trim().parse::<f64>().is_err()))
                .count(),
            2,
            "Status and Reduced chisq"
        );
    }

    #[test]
    fn estimate_start_fit_and_dismiss_share_one_row() {
        let h = window();
        let [e, s, d] = ["Estimate", "Start Fit", "Dismiss"].map(|l| h.get_by_label(l).rect());
        assert_eq!(e.center().y, s.center().y);
        assert_eq!(s.center().y, d.center().y);
        assert!(e.max.x <= s.min.x && s.max.x <= d.min.x);
    }
}

mod hosted {
    use egui_kittest::kittest::Queryable;
    use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
    use rsplot::Plot1D;
    use rsplot::egui::Color32;
    use rsplot::egui_wgpu::RendererOptions;
    use std::{cell::RefCell, rc::Rc};

    /// With popup off, the fit stays open and synced but only the host's
    /// `ui()` draws it: one "Status:" line, no floating window.
    #[test]
    fn a_fit_with_popup_off_is_drawn_only_by_the_host() {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        let mut plot = Plot1D::new(&rs, 0);
        let x: Vec<f64> = (0..=100).map(f64::from).collect();
        let y: Vec<f64> = x.iter().map(|&x| 2.0 * x + 1.0).collect();
        plot.add_curve_with_legend(&x, &y, Color32::BLUE, "line");
        plot.set_fit_open(true);
        assert!(plot.fit_widget().popup());
        plot.fit_widget_mut().set_popup(false);
        let plot = Rc::new(RefCell::new(plot));
        let host = plot.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(rsplot::egui::vec2(900.0, 900.0))
            .build_ui(move |ui| {
                let mut plot = host.borrow_mut();
                plot.show_with_toolbar(ui);
                plot.fit_widget_mut().ui(ui);
            });
        h.run();
        assert_eq!(h.query_all_by_label("Status:").count(), 1);
        assert!(plot.borrow().fit_widget().is_open());
    }
}
