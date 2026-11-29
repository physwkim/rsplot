//! `PlotWidget::roi_manager` is the manager the plot draws, so a dock sized
//! from it follows the plot's configuration.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::roi_manager::RoiManagerWidget;

#[test]
fn the_plots_roi_manager_follows_its_configuration() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = Plot2D::new(&rs, 0);
    assert!(
        plot.roi_manager()
            .create_actions()
            .iter()
            .all(|a| !a.single_shot())
    );
    plot.set_roi_single_shot(true);
    let actions = plot.roi_manager().create_actions();
    assert!(!actions.is_empty() && actions.iter().all(|a| a.single_shot()));
    // The hint is the plot's manager's own: one toolbar button per creation action.
    assert_eq!(
        plot.roi_manager().size_hint(),
        RoiManagerWidget::new().size_hint()
    );
}
