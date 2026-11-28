//! `PlotWidget` feeds `LegendSelector` rows from its curves and applies each
//! `LegendSelectorAction` (silx `LegendsDockWidget._legendSignalHandler`).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{LegendSelectorAction as A, LineStyle, PlotWidget, Symbol, YAxis};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    PlotWidget::new(&rs, 0)
}

fn two_curves(p: &mut PlotWidget) {
    let x = [0.0, 1.0, 2.0];
    let a = p.add_curve_with_legend(&x, &[0.0, 1.0, 0.0], Color32::RED, "first");
    p.add_curve_with_legend(&x, &[1.0, 0.0, 1.0], Color32::BLUE, "second");
    p.set_active_curve(Some(a));
}

#[test]
fn rows_carry_each_curves_state() {
    let mut p = plot();
    two_curves(&mut p);
    let second = p.curve_by_legend("second").unwrap();
    p.set_item_visible(second, false);
    let rows = p.legend_selector_rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].legend, "first");
    assert!(rows[0].active && rows[0].visible);
    assert_eq!(rows[0].color, Color32::RED);
    assert!(!rows[1].active && !rows[1].visible);
}

#[test]
fn actions_change_the_curve() {
    let mut p = plot();
    two_curves(&mut p);
    let second = p.curve_by_legend("second").unwrap();
    assert!(p.apply_legend_action(&A::SetActive("second".into())));
    assert_eq!(p.active_curve(), Some(second));
    assert!(p.apply_legend_action(&A::SetVisible("second".into(), false)));
    assert!(!p.is_item_visible(second));
    assert!(p.apply_legend_action(&A::SetYAxis("second".into(), YAxis::Right)));
    assert_eq!(p.curve_data(second).unwrap().y_axis, YAxis::Right);
    assert!(p.apply_legend_action(&A::SetLineStyle("second".into(), LineStyle::None)));
    assert_eq!(p.curve_data(second).unwrap().line_style, LineStyle::None);
    assert!(p.apply_legend_action(&A::SetSymbol("second".into(), Some(Symbol::Circle))));
    assert_eq!(p.curve_data(second).unwrap().symbol, Some(Symbol::Circle));
    assert!(p.apply_legend_action(&A::Remove("second".into())));
    assert!(p.curve_by_legend("second").is_none());
}

#[test]
fn rename_removes_and_re_adds_the_curve_keeping_it_active() {
    let mut p = plot();
    two_curves(&mut p);
    let before = p
        .curve_data(p.curve_by_legend("first").unwrap())
        .unwrap()
        .clone();
    assert!(p.apply_legend_action(&A::Rename {
        old: "first".into(),
        new: "renamed".into(),
    }));
    assert!(p.curve_by_legend("first").is_none());
    let h = p.curve_by_legend("renamed").unwrap();
    assert_eq!(p.active_curve(), Some(h));
    let after = p.curve_data(h).unwrap();
    assert_eq!(
        (&after.x, &after.y, after.color),
        (&before.x, &before.y, before.color)
    );
}

#[test]
fn rename_item_renames_a_curve_like_the_legend_action() {
    let mut p = plot();
    two_curves(&mut p);
    let second = p.curve_by_legend("second").unwrap();
    p.set_item_visible(second, false);
    assert!(p.rename_item(second, "renamed"));
    assert!(p.curve_by_legend("second").is_none());
    let h = p.curve_by_legend("renamed").unwrap();
    // The curve was re-added (silx "renameCurve"): the old handle is gone.
    assert_ne!(h, second);
    assert!(p.curve_data(second).is_none());
    assert!(!p.is_item_visible(h));
}

#[test]
fn item_rename_is_rejected_for_an_empty_or_existing_curve_name() {
    let mut p = plot();
    two_curves(&mut p);
    let second = p.curve_by_legend("second").unwrap();
    assert_eq!(p.validate_item_rename(second, "third"), Ok(()));
    assert_eq!(
        p.validate_item_rename(second, ""),
        Err("Invalid Curve Name".into())
    );
    assert_eq!(
        p.validate_item_rename(second, "first"),
        Err("Invalid Curve Name\nCurve already exists.".into())
    );
}
