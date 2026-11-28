//! silx `RegionOfInterestManager.addRoi` stamps the manager colour onto the
//! ROI when it is added; a later colour change leaves existing ROIs alone.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Roi};

fn rect(x: f64) -> Roi {
    Roi::Rect {
        x: (x, x + 1.0),
        y: (0.0, 1.0),
    }
}

#[test]
fn a_later_manager_colour_does_not_recolour_existing_rois() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let first = p.add_roi(rect(0.0));
    p.plot_mut().roi_color = Color32::GREEN;
    let second = p.add_roi(rect(2.0));
    assert_eq!(p.rois()[first].color, Some(Color32::RED));
    assert_eq!(p.rois()[second].color, Some(Color32::GREEN));
}

#[test]
fn add_roi_overwrites_an_explicit_colour_with_the_manager_colour() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let mut managed = rsplot::ManagedRoi::new(rect(0.0));
    managed.color = Some(Color32::BLUE);
    let i = p.add_managed_roi(managed);
    assert_eq!(
        p.rois()[i].color,
        Some(Color32::RED),
        "useManagerColor=True"
    );
}

#[test]
fn an_explicit_roi_colour_is_kept_without_use_manager_color() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let mut managed = rsplot::ManagedRoi::new(rect(0.0));
    managed.color = Some(Color32::BLUE);
    let i = p.add_managed_roi_with(managed, false);
    assert_eq!(p.rois()[i].color, Some(Color32::BLUE));
}

#[test]
fn loaded_rois_keep_their_saved_colour() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let mut managed = rsplot::ManagedRoi::new(rect(0.0));
    managed.color = Some(Color32::BLUE);
    p.add_managed_roi_with(managed, false);
    let path = std::env::temp_dir().join(format!("rsplot-roi-colour-{}.rois", std::process::id()));
    p.save_rois_to_path(&path).unwrap();
    p.clear_rois();
    p.load_rois_from_path(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(p.rois()[0].color, Some(Color32::BLUE));
}
