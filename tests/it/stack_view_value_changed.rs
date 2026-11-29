//! silx `StackView.valueChanged`: pointer motion reports the (column, row)
//! under the cursor and the displayed frame's value there, or `None` outside.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView, StackViewEvent, YAxis};

fn harness() -> (Rc<RefCell<StackView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = StackView::new(&rs, 0);
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    view.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 24.0))
        .unwrap();
    view.set_frame(1);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

#[test]
fn moving_over_the_image_reports_the_value_and_outside_reports_none() {
    let (app, mut h) = harness();
    app.borrow_mut().drain_stack_events();
    app.borrow_mut().set_limits(-2.0, 8.0, -2.0, 6.0, None);
    h.step();
    h.step();
    let at = |x: f64, y: f64| app.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
    // Every move reports, the first included (silx `onMouseMove`).
    h.hover_at(at(0.5, 0.5));
    h.step();
    h.hover_at(at(2.5, 1.5));
    h.step();
    h.hover_at(at(5.5, 1.5));
    h.step();
    let moved: Vec<_> = app
        .borrow_mut()
        .drain_stack_events()
        .into_iter()
        .filter(|e| matches!(e, StackViewEvent::ValueChanged { .. }))
        .collect();
    // Frame 1 starts at 12: row 1, column 2 is 12 + 1 * 4 + 2.
    assert_eq!(
        moved[0],
        StackViewEvent::ValueChanged {
            column: 0,
            row: 0,
            value: Some(12.0)
        }
    );
    assert_eq!(
        moved[1],
        StackViewEvent::ValueChanged {
            column: 2,
            row: 1,
            value: Some(18.0)
        }
    );
    assert_eq!(
        moved.last(),
        Some(&StackViewEvent::ValueChanged {
            column: 5,
            row: 1,
            value: None
        })
    );
}
