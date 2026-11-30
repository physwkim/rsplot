//! silx `Axis.setLimits`, which a `SyncAxes` follower is written through,
//! emits `limitsChanged` on its plot (items/axis.py:134-142,
//! PlotWidget.py:2680-2693).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget, SyncAxes};

#[test]
fn a_sync_follower_reports_limits_changed() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut a = PlotWidget::new(&rs, 0);
    let b = std::rc::Rc::new(std::cell::RefCell::new(PlotWidget::new(&rs, 1)));
    let shown = b.clone();
    let mut harness = Harness::builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            shown.borrow_mut().show(ui);
        });
    harness.step();
    let mut sync = SyncAxes::new();
    sync.sync(&mut [a.plot_mut(), b.borrow_mut().plot_mut()])
        .unwrap();
    b.borrow_mut().drain_events();

    a.set_graph_x_limits(2.0, 3.0);
    sync.sync(&mut [a.plot_mut(), b.borrow_mut().plot_mut()])
        .unwrap();
    harness.step();
    let l = b.borrow_mut().plot_mut().limits;
    assert_eq!((l.0, l.1), (2.0, 3.0));
    let events = b.borrow_mut().drain_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PlotEvent::LimitsChanged { x: (2.0, 3.0), .. })),
        "{events:?}"
    );
}
