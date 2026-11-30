//! FitAction plot flow (R2-8): the fit target seeds its range from the
//! plot's visible X window (silx `FitAction` triggered:
//! `self._setXRange(*plot.getXAxis().getLimits())`, actions/fit.py:249) and
//! a finished fit overlays the SOURCE plot as a `Fit <legend>` curve, hidden
//! while one runs or after it fails (`handle_signal`, actions/fit.py:429-451).
//!
//! Needs a GPU (real or software); mirrors `tests/it/limits_history_lifecycle.rs`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{FitWidget, Plot1D};

fn new_fit() -> rsplot::FitWidget {
    let rs = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        rsplot::egui_wgpu::RendererOptions::default(),
    );
    rsplot::install(&rs);
    rsplot::FitWidget::new(&rs, 1)
}

/// A plot showing a straight line over x = 0..100, zoomed to [20, 40].
fn zoomed_line_plot(rs: &egui_wgpu::RenderState) -> (Plot1D, rsplot::ItemHandle) {
    let mut plot = Plot1D::new(rs, 0);
    let x: Vec<f64> = (0..=100).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|&x| 0.01 * x * x + 2.0 * x + 1.0).collect();
    let handle = plot.add_curve_with_legend(&x, &y, Color32::BLUE, "line");
    plot.set_graph_x_limits(20.0, 40.0);
    (plot, handle)
}

#[test]
fn fit_target_seeds_range_from_visible_x_window() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (plot, handle) = zoomed_line_plot(&rs);
    let mut fit = new_fit();

    assert!(plot.set_fit_target(&mut fit, handle));
    fit.set_selected_choice(rsplot::FitModelChoice::Polynomial2);
    let (lo, hi) = fit.fit_range().expect("range seeded from the view window");
    assert_eq!((lo, hi), plot.x_limits(), "range = current X limits");

    // The fit then runs on the visible window only (silx fitmanager fits the
    // xmin/xmax-restricted data): degree 2 polynomial, in-range xs only.
    fit.perform_fit_choice();
    let (fx, fy) = fit.fit_curve().expect("polynomial fit succeeds");
    assert!(!fx.is_empty());
    assert!(fx.iter().all(|&v| (lo..=hi).contains(&v)), "xs ⊂ window");
    // Perfect parabola: the fitted model reproduces it on the window.
    for (&x, &y) in fx.iter().zip(fy) {
        assert!((y - (0.01 * x * x + 2.0 * x + 1.0)).abs() < 1e-6);
    }
}

#[test]
fn fit_overlay_follows_the_fit_events() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (mut plot, handle) = zoomed_line_plot(&rs);
    let mut fit = new_fit();

    assert!(plot.set_fit_target(&mut fit, handle));
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), None);
    // silx `FitManager.fit` emits no signal, so nothing is drawn.
    fit.set_selected_choice(rsplot::FitModelChoice::Polynomial2);
    fit.perform_fit_choice();
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), None);

    // FitFinished adds `Fit <legend>` on the SOURCE plot, visible.
    fit.start_fit();
    let overlay = plot
        .sync_fit_overlay(&mut fit, handle)
        .expect("overlay after FitFinished");
    assert_eq!(plot.item_legend(overlay), Some("Fit <line>"));
    assert!(plot.is_item_visible(overlay));
    assert_ne!(overlay, handle);

    // A re-fit updates the same curve (silx `fit_curve.setData`).
    fit.start_fit();
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), Some(overlay));

    // silx leaves the curve alone on new data and on an estimate.
    assert!(plot.set_fit_target(&mut fit, handle));
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), Some(overlay));
    assert!(plot.is_item_visible(overlay), "kept through new data");
    fit.estimate();
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), Some(overlay));
    assert!(plot.is_item_visible(overlay), "kept through an estimate");

    // FitStarted then FitFailed hide it.
    fit.set_initial_params(None);
    fit.start_fit();
    assert!(fit.fit_curve().is_none(), "no table: the fit fails");
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), Some(overlay));
    assert!(!plot.is_item_visible(overlay), "hidden after a failed fit");

    // And a following successful fit re-shows the same curve.
    fit.estimate();
    fit.start_fit();
    assert_eq!(plot.sync_fit_overlay(&mut fit, handle), Some(overlay));
    assert!(plot.is_item_visible(overlay));
}

/// The `Plot1D` fit window: a run draws the curve, and new data in the window
/// keeps it until the next fit starts.
#[test]
fn plot1d_keeps_the_fit_curve_through_new_data() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (plot, handle) = zoomed_line_plot(&rs);
    let plot = std::rc::Rc::new(std::cell::RefCell::new(plot));
    plot.borrow_mut().set_active_curve(Some(handle));
    plot.borrow_mut().set_fit_open(true);
    let ui_plot = plot.clone();
    let mut h = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(900.0, 900.0))
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_plot.borrow_mut().show_with_toolbar(ui);
        });
    h.step();
    {
        let mut p = plot.borrow_mut();
        let fit = p.fit_widget_mut();
        fit.set_selected_choice(rsplot::FitModelChoice::Polynomial2);
        fit.estimate();
        fit.start_fit();
    }
    h.step();
    let overlay = plot
        .borrow()
        .curve_by_legend("Fit <line>")
        .expect("fit curve");
    assert!(plot.borrow().is_item_visible(overlay));

    let x: Vec<f64> = (0..10).map(f64::from).collect();
    plot.borrow_mut().fit_widget_mut().set_data(&x, &x);
    h.step();
    h.step();
    assert!(plot.borrow().is_item_visible(overlay));
}

/// silx `_FitItemSelector`: the following fit takes the only curve and its new
/// data, drops it once a second curve makes the choice ambiguous (the fit curve
/// counts), and takes whichever curve is active.
#[test]
fn plot1d_fit_follows_the_plots_item_and_its_data() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (mut plot, line) = zoomed_line_plot(&rs);
    plot.set_active_curve(None);
    plot.set_x_range_updated_on_zoom(false);
    plot.set_fit_open(true);
    assert_eq!(plot.fit_target(), Some(line));
    let plot = std::rc::Rc::new(std::cell::RefCell::new(plot));
    let ui_plot = plot.clone();
    let mut h = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(900.0, 900.0))
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_plot.borrow_mut().show_with_toolbar(ui);
        });
    h.step();
    let range = plot.borrow().fit_widget().fit_range();

    let x: Vec<f64> = (0..50).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| 0.02 * v * v + v + 3.0).collect();
    let curve = rsplot::CurveData::new(x.clone(), y.clone(), rsplot::egui::Color32::BLUE);
    plot.borrow_mut().update_curve_data(line, &curve);
    h.step();
    assert_eq!(plot.borrow().fit_widget().y_data(), Some(y.as_slice()));
    assert_eq!(plot.borrow().fit_widget().fit_range(), range);

    {
        let mut p = plot.borrow_mut();
        let fit = p.fit_widget_mut();
        fit.set_selected_choice(rsplot::FitModelChoice::Polynomial2);
        fit.estimate();
        fit.start_fit();
    }
    h.step();
    h.step();
    let overlay = plot
        .borrow()
        .curve_by_legend("Fit <line>")
        .expect("fit curve");
    assert!(plot.borrow().is_item_visible(overlay));
    assert_eq!(plot.borrow().fit_target(), None);
    assert_eq!(plot.borrow().fit_widget().y_data(), None);

    for active in [Some(line), Some(overlay), None] {
        plot.borrow_mut().set_active_curve(active);
        h.step();
        assert_eq!(plot.borrow().fit_target(), active);
    }

    plot.borrow_mut().set_active_curve(Some(line));
    h.step();
    plot.borrow_mut()
        .set_fitted_item_updated_from_active_curve(false);
    h.step();
    assert_eq!(plot.borrow().fit_target(), None);
    assert!(plot.borrow().is_item_visible(overlay));
}

/// silx keeps the fitted legend and data (actions/fit.py:364-375): while the fit
/// does not follow the plot, removing the item leaves the fit window titled and a later fit still draws its curve.
#[test]
fn plot1d_fit_outlives_its_removed_item() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (mut plot, line) = zoomed_line_plot(&rs);
    plot.set_active_curve(Some(line));
    plot.set_fitted_item_updated_from_active_curve(false);
    plot.set_fit_open(true);
    let plot = std::rc::Rc::new(std::cell::RefCell::new(plot));
    let ui_plot = plot.clone();
    let mut h = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(900.0, 900.0))
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_plot.borrow_mut().show_with_toolbar(ui);
        });
    h.step();
    assert!(plot.borrow_mut().remove(line));
    h.step();
    {
        let mut p = plot.borrow_mut();
        let fit = p.fit_widget_mut();
        fit.set_selected_choice(rsplot::FitModelChoice::Polynomial2);
        fit.estimate();
        fit.start_fit();
    }
    h.step();
    let overlay = plot
        .borrow()
        .curve_by_legend("Fit <line>")
        .expect("fit curve");
    assert!(plot.borrow().is_item_visible(overlay));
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
    let mut fit = new_fit();
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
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
    let mut fit = new_fit();
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
    fit.set_weight_flag(true);
    fit.perform_fit_choice();
    // silx FitManager "Gaussians" + "No Background", WeightFlag=True (ref14.py)
    // also ends in this broad local minimum (seed 20.15 / 4.999 / 0.8145).
    let silx = [7.144739088432272, 6.724667893403627, 10.772529126195169];
    let r = fit.iterative_result().unwrap();
    for (got, want) in r.fit.parameters.iter().zip(silx) {
        assert!((got - want).abs() <= 1e-5 * want, "{got} vs silx {want}");
    }
    let rc = r.reduced_chisq();
    assert!((rc - 1.0473019540932293).abs() <= 1e-5 * 1.05, "chisq {rc}");
}

#[test]
fn estimate_constraints_follow_the_switches_automatically_like_silx() {
    use rsplot::Constraint::{Free, Positive};
    // silx ref18.py: "Pseudo-Voigt Line" + Constant, heavy-tailed peak.
    let xs: Vec<f64> = (0..201).map(|i| i as f64 * 0.05).collect();
    let ys: Vec<f64> = xs
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let noise = (((i * 7919) % 101) as f64 - 50.0) / 200.0;
            2.0 + 12.0 / (1.0 + ((x - 5.0) / 0.4).powi(2)).powf(0.8) + noise
        })
        .collect();
    let fit_with = |quoted_eta: bool, bg: Option<rsplot::Background>| {
        let mut fit = new_fit();
        fit.set_data(&xs, &ys);
        fit.set_selected_choice(rsplot::FitModelChoice::PseudoVoigtLine);
        if let Some(bg) = bg {
            fit.set_fit_background(bg);
        }
        fit.set_constraint_flags(rsplot::FitConstraintFlags {
            quoted_eta,
            ..Default::default()
        });
        fit.perform_fit_choice();
        let table = fit.parameter_constraints().to_vec();
        (
            table,
            fit.iterative_result().unwrap().fit.parameters.clone(),
        )
    };
    let close = |p: &[f64], silx: [f64; 5]| {
        for (g, w) in p.iter().zip(silx) {
            assert!((g - w).abs() <= 5e-3 * w.abs(), "{p:?} vs silx {silx:?}");
        }
    };
    // No background: the table is filled with silx's Positive height / FWHM.
    let (table, _) = fit_with(false, None);
    assert_eq!(table, [Positive, Free, Positive, Free]);
    // Constant background, silx order: Constant, Height, Position, FWHM, Eta.
    let (_, p) = fit_with(false, Some(rsplot::Background::Constant));
    close(
        &p,
        [
            2.1363601301606305,
            11.81477728223125,
            4.9981437910549396,
            0.9300005108618213,
            1.163090053958098,
        ],
    );
    // QuotedEtaFlag holds eta at its bound, as silx does.
    let (_, p) = fit_with(true, Some(rsplot::Background::Constant));
    close(
        &p,
        [
            2.033420467381691,
            11.60675671777634,
            4.998569580814467,
            0.980656247854708,
            0.9999991392359244,
        ],
    );
}

#[test]
fn hypermet_tails_are_fixed_or_quoted_by_count_thresholds_like_silx() {
    // silx ref20.py: FitManager "Hypermet" + Constant on a peak with a
    // shoulder; `a` sets the counts the tail thresholds look at.
    let xs: Vec<f64> = (0..201).map(|i| i as f64 * 0.1).collect();
    let fit_a = |a: f64| {
        let s = 2.5 / 2.35482;
        let ys: Vec<f64> = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let noise = (((i * 7919) % 101) as f64 - 50.0) / 200.0;
                1.0 + a * (-0.5 * ((x - 10.2) / s).powi(2)).exp()
                    + 0.03 * a * (-0.5 * ((x - 9.0) / (3.0 * s)).powi(2)).exp()
                    + noise * 0.01 * a / 50.0
            })
            .collect();
        let mut fit = new_fit();
        fit.set_data(&xs, &ys);
        fit.set_selected_choice(rsplot::FitModelChoice::Hypermet);
        fit.set_fit_background(rsplot::Background::Constant);
        fit.perform_fit_choice();
        fit.iterative_result().unwrap().fit.parameters.clone()
    };
    // Constant, G_Area, Position, FWHM, ST_Area, ST_Slope, LT_Area, LT_Slope, Step_H.
    let silx_mid = [
        7.303238682997933,
        8241.834678087836,
        10.204785237774121,
        2.5504058958112448,
        0.0,
        0.0,
        0.04533507953094339,
        5.000023484982865,
        0.0,
    ];
    let p = fit_a(3000.0);
    assert_eq!((p[5], p[4], p[8]), (0.0, 0.0, 0.0), "fixed tails {p:?}");
    for (g, w) in p.iter().zip(silx_mid) {
        assert!(
            (g - w).abs() <= 2e-3 * w.abs().max(1.0),
            "{p:?} vs silx {silx_mid:?}"
        );
    }
    let silx_big = [
        53.89418434784245,
        55364.86110092968,
        10.199012591139425,
        2.5529313981256525,
        0.008109717409166238,
        1.9998022234672286,
        0.03172108845511275,
        25.704966158822494,
        0.0028851779746075995,
    ];
    // Every tail is active here and quoted; silx stops at reduced chisq 1e4
    // with the tail ratios barely constrained, so only the Gaussian core is
    // compared (area within 1%, centre and FWHM within 0.5%), plus the quoted
    // bounds.
    let p = fit_a(20000.0);
    for i in 1..4 {
        assert!(
            (p[i] - silx_big[i]).abs() <= 1e-2 * silx_big[i],
            "{p:?} vs silx {silx_big:?}"
        );
    }
    assert!((4..9).all(|i| p[i] != 0.0), "tails active {p:?}");
    assert!((0.0001..=0.01).contains(&p[8]) && (0.001..=0.1).contains(&p[4]));
}

#[test]
fn fit_manager_estimator_runs_without_smoothing_like_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (xs, mut ys) = silx_reference_curve();
    ys[10] = 0.0;
    let mut fit = new_fit();
    fit.set_data(&xs, &ys);
    fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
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
    let rc = r.reduced_chisq();
    assert!((rc - 1.507814834082093).abs() <= 1e-5 * 1.51, "chisq {rc}");
}

/// The "Background settings" section of the FitWidget window edits the
/// `bgtheories.CONFIG` fields that the next fit reads.
#[test]
fn background_settings_ui_edits_the_config_the_fit_uses() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::RefCell;
    use std::rc::Rc;

    let fit = Rc::new(RefCell::new(new_fit()));
    fit.borrow_mut().set_open(true);
    let ui_fit = fit.clone();
    let mut harness = Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .build_ui(move |ui| ui_fit.borrow_mut().show(ui.ctx()));
    harness.run();

    assert!(!fit.borrow().background_config().smoothing);
    assert!(fit.borrow().background_config().anchors.is_none());
    assert!(fit.borrow().background_config().estimate_poly_on_strip);

    // The settings live in silx's FitConfig dialog: edits apply on OK only.
    harness
        .query_all_by_label("Configure")
        .next()
        .unwrap()
        .click();
    harness.run();
    harness
        .query_all_by_label("Background")
        .last()
        .unwrap()
        .click();
    harness.run();
    harness
        .get_by_label("Apply smoothing prior to strip")
        .click();
    harness.run();
    assert!(
        !fit.borrow().background_config().smoothing,
        "not applied before OK"
    );
    harness.get_by_label("Anchors").click();
    harness.run();
    harness.get_by_label("+ anchor").click();
    harness.run();
    harness
        .get_by_label("Fit polynomials on the strip background")
        .click();
    harness.run();
    harness.get_by_label("OK").click();
    harness.run();
    let c = fit.borrow().background_config().clone();
    assert!(c.smoothing);
    assert_eq!(c.anchors, Some(vec![0.0]));
    assert!(!c.estimate_poly_on_strip);

    // Cancel drops the edits.
    harness
        .query_all_by_label("Configure")
        .next()
        .unwrap()
        .click();
    harness.run();
    harness
        .query_all_by_label("Background")
        .last()
        .unwrap()
        .click();
    harness.run();
    harness
        .get_by_label("Apply smoothing prior to strip")
        .click();
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(fit.borrow().background_config().smoothing);
    assert!(!fit.borrow().config_dialog_is_open());
}

#[test]
fn fit_widget_returns_the_data_it_fits() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (plot, handle) = zoomed_line_plot(&rs);
    let mut fit = new_fit();
    assert!(fit.x_data().is_none() && fit.y_data().is_none());

    assert!(plot.set_fit_target(&mut fit, handle));
    let x = fit.x_data().expect("x set");
    let y = fit.y_data().expect("y set");
    assert_eq!(x.len(), 101);
    assert_eq!((x[10], y[10]), (10.0, 22.0));
}

fn open_fit_window(
    fit: std::rc::Rc<std::cell::RefCell<FitWidget>>,
) -> egui_kittest::Harness<'static> {
    fit.borrow_mut().set_open(true);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .build_ui(move |ui| fit.borrow_mut().show(ui.ctx()));
    harness.run();
    harness
}

fn gaussian_curve() -> (Vec<f64>, Vec<f64>) {
    let x: Vec<f64> = (0..100).map(f64::from).collect();
    let y = x
        .iter()
        .map(|&x| 10.0 * (-((x - 50.0) / 8.0).powi(2) / 2.0).exp() + 1.0)
        .collect();
    (x, y)
}

/// silx `FitActionsButtons`: Estimate and Start Fit stay disabled until data
/// is set (`FitWidget.setData`), Dismiss closes the window.
#[test]
fn estimate_start_fit_and_dismiss_follow_the_silx_enable_rules() {
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let mut h = open_fit_window(fit.clone());
    let disabled =
        |h: &egui_kittest::Harness<'_>, l: &str| h.get_by_label(l).accesskit_node().is_disabled();
    assert!(disabled(&h, "Estimate"));
    assert!(disabled(&h, "Start Fit"));
    assert!(!disabled(&h, "Dismiss"));

    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    h.run();
    assert!(!disabled(&h, "Estimate"));
    assert!(!disabled(&h, "Start Fit"));

    h.get_by_label("Dismiss").click();
    h.run();
    assert!(!fit.borrow().is_open());
}

/// Estimate fills the estimation column and stops (silx `FitWidget.estimate`);
/// Start Fit fits and the status line shows "Reduced chisq:".
#[test]
fn estimate_fills_the_table_then_start_fit_reports_chisq() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let mut h = open_fit_window(fit.clone());
    assert!(h.query_by_label("Status:").is_some());
    assert!(h.query_all_by_value("Ready").next().is_some());
    assert!(h.query_by_label("Reduced chisq:").is_some());

    h.get_by_label("Estimate").click();
    h.run();
    assert!(fit.borrow().initial_params().is_some(), "estimation filled");
    assert!(fit.borrow().fit_curve().is_none(), "estimate does not fit");
    assert!(h.query_all_by_value("Ready to Fit").next().is_some());

    h.get_by_label("Start Fit").click();
    h.run();
    assert!(fit.borrow().fit_curve().is_some(), "fit ran");
    let chisq = fit.borrow().iterative_result().unwrap().reduced_chisq();
    let text = rsplot::format_reduced_chisq(Some(chisq));
    assert!(h.query_all_by_value(&text).next().is_some(), "{text:?}");
    assert!(h.query_all_by_value("Ready").next().is_some());
}

/// silx `Parameters` is one table: Parameter, Estimation, Fit Value, Sigma and
/// Constraints share a single header row, visible without expanding anything.
#[test]
fn parameters_are_one_table_with_the_silx_columns() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let mut h = open_fit_window(fit.clone());
    h.get_by_label("Estimate").click();
    h.run();
    h.get_by_label("Start Fit").click();
    h.run();
    for header in [
        "Parameter",
        "Estimation",
        "Fit Value",
        "Sigma",
        "Constraints",
        "Min/Parame",
        "Max/Factor/Delta",
    ] {
        assert_eq!(
            h.query_all_by_label(header).count(),
            1,
            "{header} appears once"
        );
    }
}

/// silx `FitWidget.estimate`: every theory defines an estimate function, so
/// Estimate fills the table for each choice (Linear and the Gaussians too)
/// and does not fit.
#[test]
fn estimate_fills_the_table_for_every_choice() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    for choice in rsplot::FitModelChoice::ALL {
        let mut fit = new_fit();
        fit.set_data(&x, &y);
        fit.set_selected_choice(choice);
        fit.estimate();
        let table = fit.initial_params().unwrap_or_else(|| {
            panic!("{}: Estimate left the table empty", choice.label());
        });
        assert!(!table.is_empty(), "{}", choice.label());
        assert!(table.iter().all(|v| v.is_finite()), "{}", choice.label());
        assert!(
            fit.fit_curve().is_none(),
            "{}: Estimate fitted",
            choice.label()
        );
    }
}

fn fitted_center(fit: &FitWidget, index: usize) -> f64 {
    fit.iterative_result().expect("fitted").fit.parameters[index]
}

/// silx `FitManager.runfit` writes `fitresult` and `sigma` only: the
/// Estimation column keeps what Estimate produced.
#[test]
fn start_fit_leaves_the_estimation_column_alone() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    let mut fit = new_fit();
    fit.set_data(&x, &y);
    fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
    fit.estimate();
    let estimated = fit.initial_params().unwrap().to_vec();
    fit.start_fit();
    assert!(fit.iterative_result().is_some());
    assert_eq!(fit.initial_params().unwrap(), estimated.as_slice());
    assert_ne!(fitted_center(&fit, 2), estimated[2], "fit value differs");
}

/// silx `startFit` runs `runfit` on the table as it is: with no estimate
/// there is nothing to start from and the fit fails.
#[test]
fn start_fit_without_a_table_fails() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    let mut fit = new_fit();
    fit.set_data(&x, &y);
    fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
    fit.start_fit();
    assert!(fit.fit_curve().is_none());
}

/// The table's values and constraints seed the fit, for every kind of
/// function: pinning the center with a Fixed constraint at an edited
/// estimation must give exactly that center.
#[test]
fn start_fit_seeds_from_the_edited_table() {
    use rsplot::{Background, Constraint, FitModelChoice};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    for (choice, background) in [
        (FitModelChoice::Gaussians, Background::None),
        (FitModelChoice::Gaussians, Background::Constant),
        (FitModelChoice::Gaussians, Background::None),
        (FitModelChoice::Gaussians, Background::Constant),
    ] {
        let label = format!("{} over {background:?}", choice.label());
        let mut fit = new_fit();
        fit.set_data(&x, &y);
        fit.set_selected_choice(choice);
        fit.set_fit_background(background);
        fit.estimate();
        let mut table = fit.initial_params().expect(&label).to_vec();
        table[1] = 47.0;
        let mut constraints = fit.param_constraints().to_vec();
        constraints[1] = Constraint::Fixed;
        fit.set_initial_params(Some(table));
        fit.set_param_constraints(constraints);
        fit.start_fit();
        let nb = fit.iterative_result().expect(&label).fit.parameters.len()
            - fit.initial_params().unwrap().len();
        assert_eq!(fitted_center(&fit, nb + 1), 47.0, "{label}");
    }
}

/// silx `FitManager.get_names`: the parameter names of the table, one per
/// Estimation value, with a background theory too.
#[test]
fn parameter_names_match_the_estimation_column() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    for background in [rsplot::Background::None, rsplot::Background::Constant] {
        for choice in rsplot::FitModelChoice::ALL {
            let mut fit = new_fit();
            fit.set_data(&x, &y);
            fit.set_selected_choice(choice);
            fit.set_fit_background(background);
            fit.estimate();
            let names = fit.parameter_names();
            assert_eq!(
                names.len(),
                fit.initial_params().unwrap().len(),
                "{}",
                choice.label()
            );
        }
    }
    let mut fit = new_fit();
    fit.set_data(&x, &y);
    fit.set_selected_choice(rsplot::FitModelChoice::Lorentz);
    assert_eq!(fit.parameter_names(), ["Height1", "Position1", "FWHM1"]);
}

/// silx `FitManager.get_fitted_parameters`: the Fit Value column, one value
/// per table row (not the background's), after a fit and nothing before.
#[test]
fn fitted_parameters_are_the_fit_value_column() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (x, y) = gaussian_curve();
    for background in [rsplot::Background::None, rsplot::Background::Constant] {
        let mut fit = new_fit();
        fit.set_data(&x, &y);
        fit.set_selected_choice(rsplot::FitModelChoice::Gaussians);
        fit.set_fit_background(background);
        assert!(fit.fitted_parameters().is_none());
        fit.estimate();
        assert!(fit.fitted_parameters().is_none());
        fit.start_fit();
        let all = fitted_all(&fit);
        let values = fit.fitted_parameters().expect("fitted");
        assert_eq!(values.len(), fit.parameter_names().len());
        assert_eq!(values.as_slice(), &all[all.len() - values.len()..]);
    }
}

fn fitted_all(fit: &FitWidget) -> Vec<f64> {
    fit.iterative_result()
        .expect("fitted")
        .fit
        .parameters
        .clone()
}

#[test]
fn background_dialog_previews_the_fit_range() {
    // silx `FitWidget.setData` hands `xmin`/`xmax` to every `BackgroundDialog`.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let (plot, handle) = zoomed_line_plot(&rs);
    let mut fit = new_fit();
    assert!(plot.set_fit_target(&mut fit, handle));
    let range = fit.fit_range().expect("range seeded from the view window");
    fit.open_background_dialog();
    assert_eq!(fit.background_dialog().widget().xlimits(), Some(range));
}

/// silx `FitWidget.__configureGui` ends in `__initialParameters`, so closing
/// a configuration dialog empties the parameter table whichever button did it.
#[test]
fn closing_a_configuration_dialog_empties_the_parameter_table() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::RefCell;
    use std::rc::Rc;

    let fit = Rc::new(RefCell::new(new_fit()));
    fit.borrow_mut().set_open(true);
    let ui_fit = fit.clone();
    let mut harness = Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .build_ui(move |ui| ui_fit.borrow_mut().show(ui.ctx()));
    harness.run();

    for (nth, button) in [(0, "Cancel"), (0, "OK")] {
        fit.borrow_mut().set_initial_params(Some(vec![1.0, 2.0]));
        harness
            .query_all_by_label("Configure")
            .nth(nth)
            .unwrap()
            .click();
        harness.run();
        harness.get_by_label(button).click();
        harness.run();
        assert_eq!(fit.borrow().initial_params(), None, "{button} on FitConfig");
    }

    fit.borrow_mut()
        .set_fit_background(rsplot::Background::Strip);
    for button in ["Cancel", "OK"] {
        fit.borrow_mut().set_initial_params(Some(vec![1.0, 2.0]));
        harness
            .query_all_by_label("Configure")
            .nth(1)
            .unwrap()
            .click();
        harness.run();
        assert!(fit.borrow().background_dialog_is_open());
        harness.get_by_label(button).click();
        harness.run();
        assert_eq!(fit.borrow().initial_params(), None, "{button} on Strip");
    }
}

/// silx `FitWidget.estimate` / `startFit` report a raised error in a
/// `QMessageBox` ("Estimate Error" / "Fit Error") and emit nothing else.
#[test]
fn a_failed_estimate_or_fit_opens_a_message_box() {
    let mut fit = new_fit();
    fit.set_selected_choice(rsplot::FitModelChoice::Lorentz);
    fit.set_data(&[1.0], &[1.0]);
    assert_eq!(fit.message(), None);

    fit.estimate();
    assert_eq!(fit.message_title(), Some("Estimate Error"));
    assert_eq!(
        fit.message(),
        Some("Error on estimate: Not enough data points for the free parameters")
    );

    fit.start_fit();
    assert_eq!(fit.message_title(), Some("Fit Error"));
    assert_eq!(fit.message(), Some("Error on Fit: Singular matrix"));
}

/// The `FitConfig` QDialog's title-bar close is a reject: the window closes
/// and the table is emptied like any other close.
#[test]
fn the_fit_config_title_bar_close_rejects_it() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::RefCell;
    use std::rc::Rc;

    let fit = Rc::new(RefCell::new(new_fit()));
    fit.borrow_mut().set_open(true);
    let ui_fit = fit.clone();
    let mut harness = Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .build_ui(move |ui| ui_fit.borrow_mut().show(ui.ctx()));
    harness.run();
    fit.borrow_mut().set_initial_params(Some(vec![1.0, 2.0]));
    harness
        .query_all_by_label("Configure")
        .next()
        .unwrap()
        .click();
    harness.run();
    assert!(fit.borrow().config_dialog_is_open());
    harness.get_by_label("Close window").click();
    harness.run();
    assert!(!fit.borrow().config_dialog_is_open());
    assert_eq!(fit.borrow().initial_params(), None);
}

/// silx `FitWidget.__initialParameters` fills every row with estimation 0,
/// fit value 0 and sigma 0, shown as the number "0" — never a dash or blank.
#[test]
fn table_shows_zero_before_estimate_and_fit() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let rows = fit.borrow().parameter_names().len();
    let h = open_fit_window(fit.clone());
    assert_eq!(h.query_all_by_label("—").count(), 0, "no dash placeholder");
    // silx formats the cells "%8g" (estimation, fit value) and "%6.3g" (sigma).
    assert_eq!(h.query_all_by_label("       0").count(), rows, "fit value");
    let zero_inputs = h
        .query_all_by_role(rsplot::egui::accesskit::Role::TextInput)
        .filter(|n| n.value().as_deref() == Some("       0"))
        .count();
    assert_eq!(zero_inputs, rows, "estimation");
    assert_eq!(h.query_all_by_label("     0").count(), rows);
}

/// silx `Parameters` is a `QTableWidget` whose row header numbers the rows
/// 1..n; the first column of the rsplot table does the same.
#[test]
fn table_numbers_its_rows_from_one() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let rows = fit.borrow().parameter_names().len();
    let h = open_fit_window(fit.clone());
    for n in 1..=rows {
        assert_eq!(
            h.query_all_by_label(&n.to_string()).count(),
            1,
            "row header {n}"
        );
    }
    assert_eq!(h.query_all_by_label(&(rows + 1).to_string()).count(), 0);
}

fn edit_first_estimation_cell(h: &mut egui_kittest::Harness<'static>, text: &str) {
    use egui_kittest::kittest::Queryable;
    let role = rsplot::egui::accesskit::Role::TextInput;
    h.get_all_by_role(role)
        .next()
        .expect("estimation cell")
        .click();
    h.step();
    h.key_press_modifiers(rsplot::egui::Modifiers::COMMAND, rsplot::egui::Key::A);
    h.step();
    h.get_all_by_role(role).next().unwrap().type_text(text);
    h.step();
    h.key_press(rsplot::egui::Key::Enter);
    h.step();
    h.step();
}

/// silx edits the Estimation cell as text, before any estimate too, and
/// stores it as `"%8g" % float(text)`.
#[test]
fn estimation_cell_is_edited_as_text_before_any_estimate() {
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let mut h = open_fit_window(fit.clone());
    assert!(fit.borrow().initial_params().is_none());
    edit_first_estimation_cell(&mut h, "12.3456789");
    let fit_ref = fit.borrow();
    let p0 = fit_ref.initial_params().expect("edit created the table");
    assert_eq!(p0[0], 12.3457, "stored as the %8g text");
    assert!(p0[1..].iter().all(|&v| v == 0.0));
}

/// silx `Parameters.onCellChanged`: text that is not a number is dropped and
/// the old value stays.
#[test]
fn estimation_cell_keeps_the_old_value_when_the_text_does_not_parse() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let mut h = open_fit_window(fit.clone());
    edit_first_estimation_cell(&mut h, "5");
    edit_first_estimation_cell(&mut h, "abc");
    assert_eq!(fit.borrow().initial_params().unwrap()[0], 5.0);
    assert!(h.query_all_by_value("       5").next().is_some());
}

/// Picking ADD in a row's Constraints combo adds a parameter group; the
/// row keeps its code (silx `setCodeValue` returns False for ADD).
#[test]
fn constraints_combo_add_appends_a_peak_group() {
    use egui_kittest::kittest::Queryable;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let fit = Rc::new(RefCell::new(new_fit()));
    let (x, y) = gaussian_curve();
    fit.borrow_mut().set_data(&x, &y);
    fit.borrow_mut()
        .set_selected_choice(rsplot::FitModelChoice::Gaussians);
    let mut h = open_fit_window(fit.clone());
    assert_eq!(fit.borrow().parameter_names().len(), 3);
    // The window's first two combos pick the function and the background.
    h.get_all_by_role(rsplot::egui::accesskit::Role::ComboBox)
        .nth(2)
        .expect("constraint combo of row 1")
        .click();
    h.run();
    h.get_by_label("ADD").click();
    h.run();
    assert_eq!(fit.borrow().parameter_names().len(), 6);
    assert_eq!(h.query_all_by_label("6").count(), 1, "row header 6");
}
