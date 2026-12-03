//! silx `PlotWidget` and `BackendOpenGL` both start with a white data
//! background (`_dataBackgroundColor`/`_backgroundColor = 1., 1., 1., 1.`).

#[test]
fn a_new_plot_has_a_white_data_background() {
    assert_eq!(rsplot::Plot::new(0).data_background, egui::Color32::WHITE);
}
