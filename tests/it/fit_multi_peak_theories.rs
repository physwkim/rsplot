//! silx `FitTheories`: every peak theory estimates one parameter group per
//! peak found by the peak search. The numbers come from silx's
//! `estimate_*` run on the same two-peak curve.

use rsplot::{Constraint, DEFAULT_FIT_SENSITIVITY, FitConstraintFlags, PeakModel, guess_fwhm};

fn new_fit() -> rsplot::FitWidget {
    let rs = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        rsplot::egui_wgpu::RendererOptions::default(),
    );
    rsplot::install(&rs);
    rsplot::FitWidget::new(&rs, 1)
}

/// Gaussians (10 @ 30, fwhm 8) + (14 @ 70, fwhm 10) on a 1.0 offset with a
/// small ripple, sampled at 0..=100.
fn two_peaks() -> (Vec<f64>, Vec<f64>) {
    let x: Vec<f64> = (0..=100).map(f64::from).collect();
    let g = |x: f64, h: f64, c: f64, f: f64| {
        h * (-0.5 * ((x - c) / (f / 2.354_820_045_030_949_3)).powi(2)).exp()
    };
    let y = x
        .iter()
        .map(|&x| g(x, 10.0, 30.0, 8.0) + g(x, 14.0, 70.0, 10.0) + 1.0 + 0.05 * (7.0 * x).sin())
        .collect();
    (x, y)
}

/// (model, parameters per peak, position index in a group, silx peak positions).
const MULTI_PEAK: [(PeakModel, usize); 10] = [
    (PeakModel::Gaussian, 3),
    (PeakModel::GaussianArea, 3),
    (PeakModel::Lorentzian, 3),
    (PeakModel::LorentzianArea, 3),
    (PeakModel::PseudoVoigt, 4),
    (PeakModel::AreaPseudoVoigt, 4),
    (PeakModel::SplitGaussian, 4),
    (PeakModel::SplitLorentzian, 4),
    (PeakModel::SplitPseudoVoigt, 5),
    (PeakModel::SplitPseudoVoigt2, 6),
];

#[test]
fn every_multi_peak_theory_estimates_two_groups_at_silx_positions() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags::default();
    for (model, group) in MULTI_PEAK {
        let p = model.estimate(&x, &y, &flags).expect("estimate");
        assert_eq!(p.len(), 2 * group, "{model:?}");
        // silx: 29.99475 and 70.001161; one sample is 1.0.
        assert!((p[1] - 29.99475).abs() < 1.0, "{model:?} {p:?}");
        assert!((p[group + 1] - 70.001161).abs() < 1.0, "{model:?} {p:?}");
    }
    let (p, _) = rsplot::estimate_hypermet(&x, &y, &flags).expect("hypermet");
    assert_eq!(p.len(), 16);
    assert!((p[1] - 29.99475).abs() < 1.0 && (p[9] - 70.001161).abs() < 1.0);
}

#[test]
fn heights_are_converted_to_areas_as_silx_does() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags::default();
    // silx estimate_agauss / estimate_alorentz / estimate_apvoigt, peak 1 and 2.
    for (model, group, areas) in [
        (PeakModel::GaussianArea, 3, [85.926945, 150.059057]),
        (PeakModel::LorentzianArea, 3, [126.799353, 221.436842]),
        (PeakModel::AreaPseudoVoigt, 4, [106.363149, 185.74795]),
    ] {
        let p = model.estimate(&x, &y, &flags).unwrap();
        for (k, area) in areas.into_iter().enumerate() {
            let got = p[group * k];
            assert!(
                (got - area).abs() < 0.02 * area,
                "{model:?} {got} vs {area}"
            );
        }
    }
}

#[test]
fn split_and_eta_groups_follow_the_silx_layout() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags::default();
    let p = PeakModel::SplitPseudoVoigt2
        .estimate(&x, &y, &flags)
        .unwrap();
    assert_eq!((p[2], p[3]), (p[2], p[2]), "fwhm2 starts at fwhm1");
    assert_eq!((p[4], p[5]), (0.5, 0.5));
    assert_eq!((p[10], p[11]), (0.5, 0.5));
    let p = PeakModel::SplitGaussian.estimate(&x, &y, &flags).unwrap();
    assert_eq!(p[2], p[3]);
    assert_eq!(p[6], p[7]);
}

#[test]
fn parameter_names_carry_the_peak_index_like_silx() {
    let names = PeakModel::SplitGaussian.param_names_for(8);
    assert_eq!(
        names,
        [
            "Height1",
            "Position1",
            "LowFWHM1",
            "HighFWHM1",
            "Height2",
            "Position2",
            "LowFWHM2",
            "HighFWHM2"
        ]
    );
    assert_eq!(
        PeakModel::StepUp.param_names_for(3),
        ["Height", "Position", "FWHM"]
    );
    assert_eq!(PeakModel::Polynomial2.param_names_for(3), ["a", "b", "c"]);
}

#[test]
fn the_model_curve_is_the_sum_of_its_peak_groups() {
    let x: Vec<f64> = (0..60).map(|i| f64::from(i) * 0.5).collect();
    for (model, group) in MULTI_PEAK {
        let mut a = vec![3.0, 10.0, 2.0, 2.5, 0.3, 0.6];
        let mut b = vec![5.0, 20.0, 3.0, 3.5, 0.4, 0.7];
        a.truncate(group);
        b.truncate(group);
        let both: Vec<f64> = a.iter().chain(&b).copied().collect();
        let sum = model.eval(&x, &both);
        let (ya, yb) = (model.eval(&x, &a), model.eval(&x, &b));
        for i in 0..x.len() {
            assert!((sum[i] - (ya[i] + yb[i])).abs() < 1e-12, "{model:?} at {i}");
        }
    }
}

#[test]
fn same_fwhm_ties_every_other_peak_to_the_largest_with_the_group_stride() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags {
        same_fwhm: true,
        ..Default::default()
    };
    let factor = |reference| Constraint::Factor {
        reference,
        factor: 1.0,
    };
    // The largest peak is the second one; silx ties the first to it.
    let (_, c) = PeakModel::SplitGaussian
        .estimate_peaks(&x, &y, guess_fwhm(&y), DEFAULT_FIT_SENSITIVITY, &flags)
        .unwrap();
    assert_eq!(c[2], factor(6));
    assert_eq!(c[3], factor(7));
    assert_eq!(c[6], Constraint::Positive);
    let (_, c) = PeakModel::PseudoVoigt
        .estimate_peaks(&x, &y, guess_fwhm(&y), DEFAULT_FIT_SENSITIVITY, &flags)
        .unwrap();
    assert_eq!(c[2], factor(6));
    // silx indexes split pseudo-Voigt as if the group had 4 parameters (6/7);
    // the group has 5, so the reference is 7/8.
    let (_, c) = PeakModel::SplitPseudoVoigt
        .estimate_peaks(&x, &y, guess_fwhm(&y), DEFAULT_FIT_SENSITIVITY, &flags)
        .unwrap();
    assert_eq!((c[2], c[3]), (factor(7), factor(8)));
}

#[test]
fn eta_is_quoted_only_when_asked_and_free_otherwise() {
    let (x, y) = two_peaks();
    let (_, c) = PeakModel::PseudoVoigt
        .estimate_peaks(
            &x,
            &y,
            guess_fwhm(&y),
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
        )
        .unwrap();
    assert_eq!((c[3], c[7]), (Constraint::Free, Constraint::Free));
    let flags = FitConstraintFlags {
        quoted_eta: true,
        ..Default::default()
    };
    let (_, c) = PeakModel::PseudoVoigt
        .estimate_peaks(&x, &y, guess_fwhm(&y), DEFAULT_FIT_SENSITIVITY, &flags)
        .unwrap();
    let quoted = Constraint::Quoted { min: 0.0, max: 1.0 };
    assert_eq!((c[3], c[7]), (quoted, quoted));
}

#[test]
fn hypermet_constraints_follow_estimate_ahypermet_for_two_peaks() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags::default();
    let (_, c) = rsplot::estimate_hypermet(&x, &y, &flags).unwrap();
    assert_eq!(c.len(), 16);
    let near = |c: Constraint, lo: f64, hi: f64| match c {
        Constraint::Quoted { min, max } => (min - lo).abs() < 0.1 && (max - hi).abs() < 0.1,
        _ => false,
    };
    // silx quotes every position by `delta * fwhm` of the LAST peak
    // (fittheories.py:945-949): 29.99 +- 5.02 and 70.00 +- 5.02.
    assert!(near(c[1], 24.9713, 35.0182), "{:?}", c[1]);
    assert!(near(c[9], 64.9778, 75.0246), "{:?}", c[9]);
    assert_eq!((c[0], c[2]), (Constraint::Positive, Constraint::Positive));
    // The smaller peak's tail ratios follow the main (second) peak's.
    for (i, reference) in [(3, 11), (4, 12), (5, 13), (6, 14)] {
        assert_eq!(
            c[i],
            Constraint::Factor {
                reference,
                factor: 1.0
            }
        );
    }
    assert_eq!(c[7], Constraint::Fixed);
    assert!(c[11..16].iter().all(|&k| k == Constraint::Fixed));
}

#[test]
fn no_constraints_frees_the_split_gaussian_groups() {
    let (x, y) = two_peaks();
    let flags = FitConstraintFlags {
        no_constraints: true,
        ..Default::default()
    };
    let (_, c) = PeakModel::SplitGaussian
        .estimate_peaks(&x, &y, guess_fwhm(&y), DEFAULT_FIT_SENSITIVITY, &flags)
        .unwrap();
    assert!(c.iter().all(|&k| k == Constraint::Free));
}

#[test]
fn the_fit_widget_estimates_and_fits_two_groups_for_a_peak_theory() {
    let (x, y) = two_peaks();
    let mut fit = new_fit();
    fit.set_data(&x, &y);
    for choice in [
        rsplot::FitModelChoice::Lorentz,
        rsplot::FitModelChoice::SplitGaussian,
        rsplot::FitModelChoice::Hypermet,
    ] {
        fit.set_selected_choice(choice);
        fit.estimate();
        let names = fit.parameter_names();
        let p = fit.initial_params().expect("estimate").to_vec();
        assert_eq!(names.len(), p.len(), "{choice:?}");
        let group = p.len() / 2;
        assert_eq!(p.len(), 2 * group, "{choice:?} {p:?}");
        assert_eq!(
            names[0],
            format!("{}1", choice.peak_model().unwrap().param_names()[0])
        );
        assert!(names[group].ends_with('2'), "{names:?}");
        assert!((p[1] - 29.99475).abs() < 1.0 && (p[group + 1] - 70.001161).abs() < 1.0);
        fit.start_fit();
        assert_eq!(
            fit.fitted_parameters().expect("fitted").len(),
            p.len(),
            "{choice:?}"
        );
    }
}

#[test]
fn gaussians_are_the_gaussian_peak_model() {
    assert_eq!(
        rsplot::FitModelChoice::Gaussians.peak_model(),
        Some(PeakModel::Gaussian)
    );
}
