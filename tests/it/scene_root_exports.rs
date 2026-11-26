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
