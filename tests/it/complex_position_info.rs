//! silx `ComplexImageView` is a `Plot2D`, whose position bar shows
//! `X`, `Y`, `Data` (the value of the displayed mode) and `Dims`.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, ComplexMode, YAxis};

fn harness() -> (Rc<RefCell<ComplexImageView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ComplexImageView::new(&rs, 0);
    let data = [
        (3.0, 4.0),
        (0.0, 1.0),
        (1.0, 0.0),
        (0.0, 2.0),
        (2.0, 0.0),
        (5.0, 12.0),
    ];
    view.set_data(3, 2, &data).unwrap();
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app_ui.borrow_mut();
            v.show(ui);
            v.show_position_info(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

fn hover(app: &Rc<RefCell<ComplexImageView>>, h: &mut Harness<'static>, x: f64, y: f64) {
    let at = |x: f64, y: f64| {
        app.borrow()
            .plot()
            .data_to_pixel(x, y, YAxis::Left)
            .unwrap()
    };
    // The first hover only parks the pointer.
    h.hover_at(at(0.5, 0.5));
    h.step();
    h.hover_at(at(x, y));
    h.step();
}

#[test]
fn the_bar_shows_position_displayed_value_and_dims() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .plot_mut()
        .set_limits(-1.0, 4.0, -1.0, 3.0, None);
    h.step();
    h.step();
    assert_eq!(app.borrow().position_info_values(), ["------"; 4]);

    hover(&app, &mut h, 2.5, 1.5);
    let values = app.borrow().position_info_values();
    assert_eq!(&values[2..], ["13", "3x2"]);

    // The Data column follows the mode; the colour modes show the amplitude.
    app.borrow_mut().set_mode(ComplexMode::Real);
    hover(&app, &mut h, 2.5, 1.5);
    assert_eq!(app.borrow().position_info_values()[2], "5");
    app.borrow_mut().set_mode(ComplexMode::AmplitudePhase);
    hover(&app, &mut h, 2.5, 1.5);
    assert_eq!(app.borrow().position_info_values()[2], "13");

    // Off the image there is no value.
    hover(&app, &mut h, 3.5, 1.5);
    assert_eq!(app.borrow().position_info_values()[2], "-");
}
