//! silx `StackView` has one "Axes selection" row, inside the control widget that
//! `show_frame_controls` draws; the gallery scene must not add a second one.

#[test]
fn the_gallery_stack_view_scene_draws_the_axes_selection_once() {
    let src = include_str!("../../examples/gallery.rs");
    let scene = src
        .split("// 5. StackView")
        .nth(1)
        .and_then(|s| s.split("// 6.").next())
        .expect("stack view scene");
    assert!(scene.contains("show_frame_controls"));
    assert!(!scene.contains("perspective_ui"), "second axes row");
}
