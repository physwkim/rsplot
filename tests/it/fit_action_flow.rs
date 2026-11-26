//! FitAction plot flow (R2-8): the fit target seeds its range from the
//! plot's visible X window (silx `FitAction` triggered:
//! `self._setXRange(*plot.getXAxis().getLimits())`, actions/fit.py:249) and
//! the fit result overlays the SOURCE plot as a `Fit <legend>` curve, hidden
//! while no result exists (`handle_signal`, actions/fit.py:429-451).
//!
//! Needs a GPU (real or software); mirrors `tests/it/limits_history_lifecycle.rs`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{FitWidget, Plot1D};

/// A plot showing a straight line over x = 0..100, zoomed to [20, 40].
fn zoomed_line_plot(rs: &egui_wgpu::RenderState) -> (Plot1D, rsplot::ItemHandle) {
    let mut plot = Plot1D::new(rs, 0);
    let x: Vec<f64> = (0..=100).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|&x| 2.0 * x + 1.0).collect();
    let handle = plot.add_curve_with_legend(&x, &y, Color32::BLUE, "line");
    plot.set_graph_x_limits(20.0, 40.0);
    (plot, handle)
}

#[test]
fn fit_target_seeds_range_from_visible_x_window() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (plot, handle) = zoomed_line_plot(&rs);
    let mut fit = FitWidget::new(&rs, 1);

    assert!(plot.set_fit_target(&mut fit, handle));
    let (lo, hi) = fit.fit_range().expect("range seeded from the view window");
    assert_eq!((lo, hi), plot.x_limits(), "range = current X limits");

    // The fit then runs on the visible window only (silx fitmanager fits the
    // xmin/xmax-restricted data): default Linear model, in-range xs only.
    fit.perform_fit_choice();
    let (fx, fy) = fit.fit_curve().expect("linear fit succeeds");
    assert!(!fx.is_empty());
    assert!(fx.iter().all(|&v| (lo..=hi).contains(&v)), "xs ⊂ window");
    // Perfect line: the fitted model reproduces y = 2x + 1 on the window.
    for (&x, &y) in fx.iter().zip(fy) {
        assert!((y - (2.0 * x + 1.0)).abs() < 1e-9);
    }
}

#[test]
fn fit_overlay_appears_updates_in_place_and_hides_without_result() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (mut plot, handle) = zoomed_line_plot(&rs);
    let mut fit = FitWidget::new(&rs, 1);

    // No fit yet → no overlay is created (silx adds the curve only on
    // FitFinished).
    assert!(plot.set_fit_target(&mut fit, handle));
    assert_eq!(plot.sync_fit_overlay(&fit, handle), None);

    // A successful fit adds `Fit <legend>` on the SOURCE plot, visible.
    fit.perform_fit_choice();
    let overlay = plot
        .sync_fit_overlay(&fit, handle)
        .expect("overlay after FitFinished");
    assert_eq!(plot.item_legend(overlay), Some("Fit <line>"));
    assert!(plot.is_item_visible(overlay));
    assert_ne!(overlay, handle);

    // A re-fit updates the same overlay handle in place (silx
    // `fit_curve.setData`), no duplicate curve.
    fit.perform_fit_choice();
    assert_eq!(plot.sync_fit_overlay(&fit, handle), Some(overlay));

    // New data clears the fit result → the overlay is HIDDEN, not removed
    // (silx FitStarted/FitFailed → setVisible(False)).
    assert!(plot.set_fit_target(&mut fit, handle));
    assert_eq!(plot.sync_fit_overlay(&fit, handle), Some(overlay));
    assert!(!plot.is_item_visible(overlay), "hidden while no result");

    // And a following successful fit re-shows the same curve.
    fit.perform_fit_choice();
    assert_eq!(plot.sync_fit_overlay(&fit, handle), Some(overlay));
    assert!(plot.is_item_visible(overlay));
}

/// The `ref1.py` curve (silx FitManager reference): a Gaussian (height 20,
/// centre 5, FWHM 0.8) on `3 + 0.4 x` with deterministic noise.
fn silx_reference_curve() -> (Vec<f64>, Vec<f64>) {
    let xs: Vec<f64> = (0..201).map(|i| 10.0 * f64::from(i) / 200.0).collect();
    let s = 0.8 / 2.35482;
    let ys = xs
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let noise = ((i * 7919) % 101) as f64 / 200.0 - 0.25;
            3.0 + 0.4 * x + 20.0 * (-0.5 * ((x - 5.0) / s).powi(2)).exp() + noise
        })
        .collect();
    (xs, ys)
}

#[test]
fn weight_flag_weights_the_fit_like_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (xs, ys) = silx_reference_curve();
    let mut fit = FitWidget::new(&rs, 1);
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::MultiGaussian);
    fit.set_fit_background(rsplot::Background::Constant);

    // silx FitManager "Gaussians" + "Constant" background, WeightFlag=True.
    let silx = [
        4.6474799789791685,
        20.116351841880082,
        5.009044816930685,
        0.8268563290930959,
    ];
    fit.perform_fit_choice();
    let plain = fit.iterative_result().unwrap().fit.parameters.clone();
    assert!((plain[0] - silx[0]).abs() > 1e-3, "unweighted differs");

    fit.set_weight_flag(true);
    fit.perform_fit_choice();
    let weighted = &fit.iterative_result().unwrap().fit.parameters;
    for (got, want) in weighted.iter().zip(silx) {
        assert!((got - want).abs() <= 1e-5 * want, "{got} vs silx {want}");
    }

    // silx raises (NaN sigma) for a negative y under sqrt: the fit fails.
    let mut neg = ys.clone();
    neg[10] = -1.0;
    fit.set_data(&xs, &neg);
    fit.perform_fit_choice();
    assert!(fit.fit_curve().is_none());
    assert!(fit.iterative_result().is_none());

    // Explicit sigma weights the fit without the flag (silx sets WeightFlag).
    fit.set_weight_flag(false);
    let sigma: Vec<f64> = (0..xs.len())
        .map(|i| 0.1 + 0.05 * i as f64 / xs.len() as f64 * 10.0)
        .collect();
    fit.set_data_with_sigma(&xs, &ys, Some(&sigma));
    fit.perform_fit_choice();
    let p = &fit.iterative_result().unwrap().fit.parameters;
    assert!((p[0] - 3.787920249184972).abs() <= 1e-5 * 3.79);
}

#[test]
fn weighted_fit_without_background_reaches_the_same_minimum_as_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (xs, ys) = silx_reference_curve();
    let mut fit = FitWidget::new(&rs, 1);
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::MultiGaussian);
    fit.set_weight_flag(true);
    fit.perform_fit_choice();
    // silx FitManager "Gaussians" + "No Background", WeightFlag=True (ref14.py)
    // also ends in this broad local minimum (seed 20.15 / 4.999 / 0.8145).
    let silx = [7.144739088432272, 6.724667893403627, 10.772529126195169];
    let r = fit.iterative_result().unwrap();
    for (got, want) in r.fit.parameters.iter().zip(silx) {
        assert!((got - want).abs() <= 1e-5 * want, "{got} vs silx {want}");
    }
    let rc = r.reduced_chisq().unwrap();
    assert!((rc - 1.0473019540932293).abs() <= 1e-5 * 1.05, "chisq {rc}");
}

#[test]
fn constraint_switches_fill_the_parameter_table_like_silx_estimate_pvoigt() {
    use rsplot::Constraint::{Free, Positive, Quoted};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut fit = FitWidget::new(&rs, 1);
    fit.set_data(&[0.0, 5.0, 10.0], &[1.0, 3.0, 1.0]);
    fit.set_selected_choice(rsplot::FitModelChoice::IterativePseudoVoigt);
    fit.set_constraint_flags(rsplot::FitConstraintFlags {
        quoted_eta: true,
        quoted_position: true,
        ..Default::default()
    });
    fit.apply_constraint_flags_to_parameters();
    // silx estimate_pvoigt cons (ref17.py): Height, Center, FWHM, Eta, Background.
    assert_eq!(
        fit.parameter_constraints(),
        [
            Positive,
            Quoted {
                min: 0.0,
                max: 10.0
            },
            Positive,
            Quoted { min: 0.0, max: 1.0 },
            Free
        ]
    );
}

#[test]
fn fit_manager_estimator_runs_without_smoothing_like_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (xs, mut ys) = silx_reference_curve();
    ys[10] = 0.0;
    let mut fit = FitWidget::new(&rs, 1);
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::MultiGaussian);
    fit.set_fit_background(rsplot::Background::Constant);
    fit.perform_fit_choice();
    // silx FitManager "Gaussians" + "Constant" on this curve: its estimator
    // runs with the manager's SmoothingFlag=False (ref9.py).
    let silx = [
        4.98182573437383,
        19.990647611014094,
        5.005608838849851,
        0.8018382059909899,
    ];
    let r = fit.iterative_result().unwrap();
    for (got, want) in r.fit.parameters.iter().zip(silx) {
        assert!((got - want).abs() <= 1e-5 * want, "{got} vs silx {want}");
    }
    let rc = r.reduced_chisq().unwrap();
    assert!((rc - 1.507814834082093).abs() <= 1e-5 * 1.51, "chisq {rc}");
}

#[test]
fn weight_flag_weights_the_linear_choice_like_silx_leastsq() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (xs, ys) = silx_reference_curve();
    let mut fit = FitWidget::new(&rs, 1);
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::Linear);
    fit.set_weight_flag(true);
    fit.perform_fit_choice();
    // silx `leastsq(lambda x, m, c: m * x + c, ..., sigma=sqrt(y))`.
    let (m, c) = (0.4471723940803459, 3.3253431691506417);
    let (xf, yf) = fit.fit_curve().unwrap();
    for (x, y) in xf.iter().zip(yf) {
        assert!(
            (y - (m * x + c)).abs() <= 1e-5 * y.abs().max(1.0),
            "{y} at {x}"
        );
    }
}
