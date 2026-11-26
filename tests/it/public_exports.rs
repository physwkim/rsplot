//! The scene position readout and cut-plane types are reachable from the crate root.

#[test]
fn position_reading_and_complex_cut_plane_are_exported() {
    let _ = std::any::type_name::<rsplot::PositionReading>();
    let _ = std::any::type_name::<rsplot::ComplexCutPlane>();
}
