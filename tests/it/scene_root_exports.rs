//! The scene panel and scalar-field types are reachable from the crate root.

use rsplot::{
    CutPlaneImage, GroupPropertiesState, MAX_LINE_WIDTH, MAX_MARKER_SIZE, ScenePositionInfo,
    SelectedRegion, scene_group_properties,
};

#[test]
fn scene_types_are_exported_at_the_root() {
    let _: fn(&mut rsplot::egui::Ui, &mut _, _, &mut GroupPropertiesState) = scene_group_properties;
    assert_eq!((MAX_MARKER_SIZE, MAX_LINE_WIDTH), (20, 10));
    let _ = std::mem::size_of::<(CutPlaneImage, SelectedRegion, ScenePositionInfo)>();
}

#[test]
fn position_info_row_has_silx_tooltip_over_its_fields() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    let mut info = ScenePositionInfo::new();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .build_ui(move |ui| info.ui(ui));
    h.run();
    h.get_by_label_contains("Item:").hover();
    h.run();
    h.get_by_label("Double-click on a data point to show its value");
}
