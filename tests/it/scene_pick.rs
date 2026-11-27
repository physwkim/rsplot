//! CPU pick traversal for `SceneWidget::pick` (plot3d PK2): a click is
//! unprojected into a ray (no GPU readback) and intersected with the scene's
//! data geometry. These tests are render-free — they build a `SceneWidget`
//! (which needs a headless wgpu `RenderState` only to install the scene
//! resources), set a known triangle / point, frame a fixed viewpoint, and assert
//! the pick lands where the geometry is.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    CameraFace, GeometryItem, HeightMapData, ImageInterpolation, PointMarker, Scatter2D,
    Scatter2DVisualization, Scatter3D, Scene3dGeometry, Scene3dImageLayer, Scene3dTexturedMesh,
    ScenePickKind, SceneWidget, Vec3,
};

/// A textured-mesh quad (two triangles) spanning `(0,0)..(1,1)` in the `z` plane,
/// standing in for the cut plane's colormapped slice.
fn cut_plane_quad(z: f32) -> Scene3dTexturedMesh {
    Scene3dTexturedMesh {
        pixels: vec![255; 4], // 1×1 white texel
        width: 1,
        height: 1,
        vertices: vec![
            [0.0, 0.0, z],
            [1.0, 0.0, z],
            [1.0, 1.0, z],
            [0.0, 0.0, z],
            [1.0, 1.0, z],
            [0.0, 1.0, z],
        ],
        uvs: vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ],
        interpolation: ImageInterpolation::Nearest,
    }
}

/// Frame a unit-box scene from the Front viewpoint, with the camera sized
/// square so the centre-screen ray is unambiguous. `pick` reads the widget's own
/// CPU geometry + camera, so the `RenderState` (only needed to install the scene
/// resources at construction) need not outlive this helper.
fn front_view_widget(id: u64, geometry: Scene3dGeometry) -> SceneWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, id);
    w.add_item(GeometryItem::new(geometry));
    w.set_viewpoint(CameraFace::Front); // look along -Z through the box centre
    w.camera_mut().set_size((200.0, 200.0));
    w
}

#[test]
fn pick_sees_tree_edits_without_an_explicit_sync() {
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.5],
        [1.0, 0.0, 0.5],
        [0.5, 1.0, 0.5],
        Color32::WHITE,
    );
    let mut w = front_view_widget(20, geo);
    assert!(w.pick((0.0, 0.0)).is_some());
    let id = w.tree().children(w.tree().root())[0];
    w.tree_mut().set_visible(id, false);
    assert!(
        w.pick((0.0, 0.0)).is_none(),
        "hidden item must not be picked"
    );
    assert!(w.content().is_empty());
}

#[test]
fn pick_hits_surface_under_screen_centre() {
    // A triangle in the z = 0.5 plane covering the box centre (0.5, 0.5).
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.5],
        [1.0, 0.0, 0.5],
        [0.5, 1.0, 0.5],
        Color32::WHITE,
    );
    let mut w = front_view_widget(21, geo);

    let pick = w.pick((0.0, 0.0)).expect("centre ray hits the triangle");
    assert_eq!(pick.kind, ScenePickKind::Surface);
    // The hit lies on the z = 0.5 plane near the box centre.
    assert!(
        (pick.position.z - 0.5).abs() < 1e-3,
        "hit z = {} (want 0.5)",
        pick.position.z
    );
    assert!(
        (pick.position.x - 0.5).abs() < 0.1,
        "hit x = {}",
        pick.position.x
    );
    assert!(
        (pick.position.y - 0.5).abs() < 0.25,
        "hit y = {}",
        pick.position.y
    );
}

#[test]
fn pick_misses_when_ray_clears_the_geometry() {
    // A small triangle near one corner; the centre ray does not cross it and
    // there are no points, so the pick is empty.
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.5],
        [0.1, 0.0, 0.5],
        [0.0, 0.1, 0.5],
        Color32::WHITE,
    );
    let mut w = front_view_widget(22, geo);
    assert!(
        w.pick((0.0, 0.0)).is_none(),
        "centre ray must miss the corner triangle"
    );
}

#[test]
fn pick_selects_scatter_point_under_the_cursor() {
    // A single scatter point at the box centre; the centre ray hits it.
    let mut geo = Scene3dGeometry::new();
    geo.add_point([0.5, 0.5, 0.5], Color32::WHITE, 12.0, PointMarker::Circle);
    let mut w = front_view_widget(23, geo);

    let pick = w.pick((0.0, 0.0)).expect("centre ray hits the point");
    assert_eq!(pick.kind, ScenePickKind::Point { index: 0 });
    assert!((pick.position.x - 0.5).abs() < 1e-6);
    assert!((pick.position.y - 0.5).abs() < 1e-6);
    assert!((pick.position.z - 0.5).abs() < 1e-6);
}

#[test]
fn pick_point_tolerance_is_silx_square_of_half_marker_size() {
    // silx `_getPickingDistances` = max(size / 2, 3) px, tested as a square
    // (`|Δ| < threshold` per axis). Viewport 200 px: 1 px = 0.01 NDC. Click
    // offsets are in NDC; silx hits/misses were measured on the same scene.
    let pick_at = |size: f32, px: f32, py: f32| {
        let mut geo = Scene3dGeometry::new();
        geo.add_point([0.5, 0.5, 0.5], Color32::WHITE, size, PointMarker::Circle);
        // Two far points give the item bounds around the click: silx tests
        // an item only inside the screen box of its vertex bounds, which a
        // lone point does not have.
        for corner in [[0.3, 0.3, 0.5], [0.7, 0.7, 0.5]] {
            geo.add_point(corner, Color32::WHITE, 1.0, PointMarker::Circle);
        }
        let mut w = front_view_widget(24, geo);
        w.pick((px * 0.01, py * 0.01)).is_some()
    };
    // size 6 → 3 px: the square corner (2.9, 2.9) hits, 3.1 on one axis misses.
    assert!(pick_at(6.0, 2.9, 2.9));
    assert!(!pick_at(6.0, 3.1, 0.0));
    assert!(!pick_at(6.0, 0.0, 3.1));
    // size 2 → floor of 3 px.
    assert!(pick_at(2.0, 2.9, 0.0));
    assert!(!pick_at(2.0, 3.1, 0.0));
    // size 15 → 7.5 px.
    assert!(pick_at(15.0, 7.4, 7.4));
    assert!(!pick_at(15.0, 7.6, 0.0));
}

#[test]
fn pick_prefers_the_nearer_surface() {
    // Two centre-covering triangles at z = 0.2 and z = 0.8. From the Front view
    // (camera on the +Z side looking toward -Z) the z = 0.8 plane is nearer, so
    // it must win.
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.2],
        [1.0, 0.0, 0.2],
        [0.5, 1.0, 0.2],
        Color32::WHITE,
    );
    geo.add_triangle(
        [0.0, 0.0, 0.8],
        [1.0, 0.0, 0.8],
        [0.5, 1.0, 0.8],
        Color32::WHITE,
    );
    let mut w = front_view_widget(24, geo);

    let pick = w.pick((0.0, 0.0)).expect("centre ray hits a triangle");
    assert_eq!(pick.kind, ScenePickKind::Surface);
    assert!(
        (pick.position.z - 0.8).abs() < 1e-2,
        "nearer plane (z=0.8) should win, got z = {}",
        pick.position.z
    );
}

#[test]
fn pick_hits_the_cut_plane_textured_mesh() {
    // R2-50: silx's gesture anchors read the depth buffer, which contains every
    // rendered fragment including the cut plane (a textured mesh). The traversal
    // must intersect textured meshes so orbit/pan/zoom anchor on the slice rather
    // than the far plane.
    let mut geo = Scene3dGeometry::new();
    geo.add_textured_mesh(cut_plane_quad(0.5));
    let mut w = front_view_widget(28, geo);

    let pick = w
        .pick((0.0, 0.0))
        .expect("centre ray hits the cut-plane mesh");
    assert!(matches!(
        pick.kind,
        ScenePickKind::TexturedSurface { mesh: 0, .. }
    ));
    assert!(
        (pick.position.z - 0.5).abs() < 1e-3,
        "hit z = {} (want 0.5)",
        pick.position.z
    );
    assert!(
        (pick.position.x - 0.5).abs() < 0.1,
        "hit x = {}",
        pick.position.x
    );
    assert!(
        (pick.position.y - 0.5).abs() < 0.1,
        "hit y = {}",
        pick.position.y
    );
}

#[test]
fn pick_orders_cut_plane_against_data_surface_by_depth() {
    // The cut-plane channel competes in the same nearest-by-depth selection as
    // the data triangles. From the Front view (+Z looking toward -Z) the larger
    // z is nearer.
    // Cut plane nearer (z=0.8) than the data triangle (z=0.2) → cut plane wins.
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.2],
        [1.0, 0.0, 0.2],
        [0.5, 1.0, 0.2],
        Color32::WHITE,
    );
    geo.add_textured_mesh(cut_plane_quad(0.8));
    let mut w = front_view_widget(29, geo);
    let pick = w.pick((0.0, 0.0)).expect("centre ray hits geometry");
    assert!(matches!(
        pick.kind,
        ScenePickKind::TexturedSurface { mesh: 0, .. }
    ));
    assert!(
        (pick.position.z - 0.8).abs() < 1e-2,
        "nearer cut plane wins, z={}",
        pick.position.z
    );

    // Data triangle nearer (z=0.8) than the cut plane (z=0.2) → the surface wins.
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle(
        [0.0, 0.0, 0.8],
        [1.0, 0.0, 0.8],
        [0.5, 1.0, 0.8],
        Color32::WHITE,
    );
    geo.add_textured_mesh(cut_plane_quad(0.2));
    let mut w = front_view_widget(30, geo);
    let pick = w.pick((0.0, 0.0)).expect("centre ray hits geometry");
    assert_eq!(pick.kind, ScenePickKind::Surface);
    assert!(
        (pick.position.z - 0.8).abs() < 1e-2,
        "nearer surface wins, z={}",
        pick.position.z
    );
}

/// The NDC (x, y) where `world` projects with the widget's current camera —
/// used to aim a pick exactly at a known data point.
fn ndc_of(w: &SceneWidget, world: Vec3) -> (f32, f32) {
    let p = w.camera().matrix().transform_point(world, true);
    (p.x, p.y)
}

#[test]
fn pick_scatter2d_lines_mode_hits_data_points_not_segments() {
    // silx picks LINES mode at the data points with a 5 px square threshold
    // (items/scatter.py:509-511), never along the segments.
    let scatter = Scatter2D::new()
        .with_data(&[0.25, 0.75, 0.5], &[0.25, 0.25, 0.75], &[0.0, 1.0, 2.0])
        .with_visualization(Scatter2DVisualization::Lines);
    let mut geo = Scene3dGeometry::new();
    scatter.append_to(&mut geo);
    assert_eq!(
        geo.line_pick_anchors().len(),
        3,
        "one anchor per data point"
    );
    let mut w = front_view_widget(25, geo);

    // Aim exactly at data point 1 → LinePoint with that index.
    let target = Vec3::new(0.75, 0.25, 0.0);
    let pick = w.pick(ndc_of(&w, target)).expect("hits the data point");
    assert_eq!(pick.kind, ScenePickKind::LinePoint { index: 1 });
    assert!((pick.position.x - 0.75).abs() < 1e-6);
    assert!((pick.position.y - 0.25).abs() < 1e-6);

    // Aim at the midpoint of the edge between points 0 and 1: on the drawn
    // segment but ~50 px from either endpoint at this zoom → no pick.
    let mid = Vec3::new(0.5, 0.25, 0.0);
    assert!(
        w.pick(ndc_of(&w, mid)).is_none(),
        "silx picks the points, not the line segments"
    );
}

#[test]
fn pick_image_quad_returns_row_and_column() {
    // A 3×2-pixel image layer at origin (0,0,0.5), 0.25 world units per pixel
    // → spans (0..0.75, 0..0.5) in the z = 0.5 plane.
    let mut geo = Scene3dGeometry::new();
    geo.add_image_layer(Scene3dImageLayer {
        pixels: vec![255; 3 * 2 * 4],
        width: 3,
        height: 2,
        origin: [0.0, 0.0, 0.5],
        scale: [0.25, 0.25],
        interpolation: ImageInterpolation::Nearest,
    });
    let mut w = front_view_widget(26, geo);

    // Aim inside pixel (row 1, col 2): world (0.6, 0.3) → col 0.6/0.25 = 2.4,
    // row 0.3/0.25 = 1.2 (silx _pickFull floors to ints, image.py:72-77).
    let target = Vec3::new(0.6, 0.3, 0.5);
    let pick = w.pick(ndc_of(&w, target)).expect("ray crosses the image");
    assert_eq!(
        pick.kind,
        ScenePickKind::Image {
            image: 0,
            row: 1,
            col: 2
        }
    );
    // The hit position is the world-space plane intersection.
    assert!((pick.position.x - 0.6).abs() < 1e-3);
    assert!((pick.position.y - 0.3).abs() < 1e-3);
    assert!((pick.position.z - 0.5).abs() < 1e-3);

    // Just past the last column (x = 0.9 → col 3.6 ≥ width 3): outside image
    // (silx rejects row/column past the data shape, image.py:78-84).
    assert!(w.pick(ndc_of(&w, Vec3::new(0.9, 0.3, 0.5))).is_none());
    // Behind the origin corner (negative image coordinates): rejected too.
    assert!(w.pick(ndc_of(&w, Vec3::new(-0.2, 0.3, 0.5))).is_none());
}

#[test]
fn pick_follows_the_item_transform() {
    // silx applies the DataItem3D transform stack (items/core.py:288-315) to
    // rendering AND picking through the shared scene graph. Here the composed
    // matrix is baked into the geometry at append time, so the pick traversal
    // reads exactly the positions the renderer draws — assert that a
    // transformed point picks at its transformed location and no longer at
    // its raw one.
    let mut scatter = Scatter3D::new().with_data(&[0.2], &[0.2], &[0.5], &[1.0]);
    scatter.transform_mut().set_translation(0.4, 0.2, 0.0);
    let mut geo = Scene3dGeometry::new();
    scatter.append_to(&mut geo);
    let mut w = front_view_widget(27, geo);

    let target = Vec3::new(0.6, 0.4, 0.5);
    let pick = w.pick(ndc_of(&w, target)).expect("transformed point picks");
    assert_eq!(pick.kind, ScenePickKind::Point { index: 0 });
    assert!((pick.position.x - 0.6).abs() < 1e-6);
    assert!((pick.position.y - 0.4).abs() < 1e-6);
    assert!((pick.position.z - 0.5).abs() < 1e-6);

    // The raw (untransformed) location no longer picks anything.
    assert!(w.pick(ndc_of(&w, Vec3::new(0.2, 0.2, 0.5))).is_none());

    // Item bounds report the same composed transform.
    let (lo, hi) = scatter.bounds().expect("has data");
    assert!((lo.x - 0.6).abs() < 1e-6 && (lo.y - 0.4).abs() < 1e-6);
    assert!((hi.x - 0.6).abs() < 1e-6 && (hi.z - 0.5).abs() < 1e-6);
}

/// `(px, py, row, col, x, y)` for each 15 px grid click (5..200) over a 200×200
/// viewport that silx `SceneWidget` resolves on `addImage` of a 3×4 array
/// (`Group.pickItems`); every other grid click misses.
#[rustfmt::skip]
const SILX_IMAGE_PICKS: [(u32, u32, usize, usize, f32, f32); 80] = [
    (35, 50, 2, 0, 0.331, 2.781), (50, 50, 2, 0, 0.719, 2.781), (65, 50, 2, 1, 1.107, 2.781), (80, 50, 2, 1, 1.495, 2.781),
    (95, 50, 2, 1, 1.884, 2.781), (110, 50, 2, 2, 2.272, 2.781), (125, 50, 2, 2, 2.66, 2.781), (140, 50, 2, 3, 3.048, 2.781),
    (155, 50, 2, 3, 3.436, 2.781), (170, 50, 2, 3, 3.825, 2.781), (35, 65, 2, 0, 0.331, 2.393), (50, 65, 2, 0, 0.719, 2.393),
    (65, 65, 2, 1, 1.107, 2.393), (80, 65, 2, 1, 1.495, 2.393), (95, 65, 2, 1, 1.884, 2.393), (110, 65, 2, 2, 2.272, 2.393),
    (125, 65, 2, 2, 2.66, 2.393), (140, 65, 2, 3, 3.048, 2.393), (155, 65, 2, 3, 3.436, 2.393), (170, 65, 2, 3, 3.825, 2.393),
    (35, 80, 2, 0, 0.331, 2.005), (50, 80, 2, 0, 0.719, 2.005), (65, 80, 2, 1, 1.107, 2.005), (80, 80, 2, 1, 1.495, 2.005),
    (95, 80, 2, 1, 1.884, 2.005), (110, 80, 2, 2, 2.272, 2.005), (125, 80, 2, 2, 2.66, 2.005), (140, 80, 2, 3, 3.048, 2.005),
    (155, 80, 2, 3, 3.436, 2.005), (170, 80, 2, 3, 3.825, 2.005), (35, 95, 1, 0, 0.331, 1.616), (50, 95, 1, 0, 0.719, 1.616),
    (65, 95, 1, 1, 1.107, 1.616), (80, 95, 1, 1, 1.495, 1.616), (95, 95, 1, 1, 1.884, 1.616), (110, 95, 1, 2, 2.272, 1.616),
    (125, 95, 1, 2, 2.66, 1.616), (140, 95, 1, 3, 3.048, 1.616), (155, 95, 1, 3, 3.436, 1.616), (170, 95, 1, 3, 3.825, 1.616),
    (35, 110, 1, 0, 0.331, 1.228), (50, 110, 1, 0, 0.719, 1.228), (65, 110, 1, 1, 1.107, 1.228), (80, 110, 1, 1, 1.495, 1.228),
    (95, 110, 1, 1, 1.884, 1.228), (110, 110, 1, 2, 2.272, 1.228), (125, 110, 1, 2, 2.66, 1.228), (140, 110, 1, 3, 3.048, 1.228),
    (155, 110, 1, 3, 3.436, 1.228), (170, 110, 1, 3, 3.825, 1.228), (35, 125, 0, 0, 0.331, 0.84), (50, 125, 0, 0, 0.719, 0.84),
    (65, 125, 0, 1, 1.107, 0.84), (80, 125, 0, 1, 1.495, 0.84), (95, 125, 0, 1, 1.884, 0.84), (110, 125, 0, 2, 2.272, 0.84),
    (125, 125, 0, 2, 2.66, 0.84), (140, 125, 0, 3, 3.048, 0.84), (155, 125, 0, 3, 3.436, 0.84), (170, 125, 0, 3, 3.825, 0.84),
    (35, 140, 0, 0, 0.331, 0.452), (50, 140, 0, 0, 0.719, 0.452), (65, 140, 0, 1, 1.107, 0.452), (80, 140, 0, 1, 1.495, 0.452),
    (95, 140, 0, 1, 1.884, 0.452), (110, 140, 0, 2, 2.272, 0.452), (125, 140, 0, 2, 2.66, 0.452), (140, 140, 0, 3, 3.048, 0.452),
    (155, 140, 0, 3, 3.436, 0.452), (170, 140, 0, 3, 3.825, 0.452), (35, 155, 0, 0, 0.331, 0.064), (50, 155, 0, 0, 0.719, 0.064),
    (65, 155, 0, 1, 1.107, 0.064), (80, 155, 0, 1, 1.495, 0.064), (95, 155, 0, 1, 1.884, 0.064), (110, 155, 0, 2, 2.272, 0.064),
    (125, 155, 0, 2, 2.66, 0.064), (140, 155, 0, 3, 3.048, 0.064), (155, 155, 0, 3, 3.436, 0.064), (170, 155, 0, 3, 3.825, 0.064),
];

#[test]
fn pick_image_matches_silx_grid_of_clicks() {
    let mut geo = Scene3dGeometry::new();
    geo.add_image_layer(Scene3dImageLayer {
        pixels: vec![255; 4 * 3 * 4],
        width: 4,
        height: 3,
        origin: [0.0, 0.0, 0.0],
        scale: [1.0, 1.0],
        interpolation: ImageInterpolation::Nearest,
    });
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 27);
    w.add_item(GeometryItem::new(geo));
    w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 3.0, 0.0)));
    w.camera_mut().set_size((200.0, 200.0));
    w.set_viewpoint(CameraFace::Front);
    for py in (5..200).step_by(15) {
        for px in (5..200).step_by(15) {
            // silx `windowToNdc` puts integer clicks at the pixel centre.
            let ndc = (
                (px as f32 + 0.5) / 100.0 - 1.0,
                1.0 - (py as f32 + 0.5) / 100.0,
            );
            let want = SILX_IMAGE_PICKS.iter().find(|h| h.0 == px && h.1 == py);
            match (w.pick(ndc), want) {
                (None, None) => {}
                (Some(p), Some(&(_, _, row, col, x, y))) => {
                    assert_eq!(
                        p.kind,
                        ScenePickKind::Image { image: 0, row, col },
                        "({px},{py})"
                    );
                    assert!(
                        (p.position.x - x).abs() < 2e-3,
                        "({px},{py}) x {}",
                        p.position.x
                    );
                    assert!(
                        (p.position.y - y).abs() < 2e-3,
                        "({px},{py}) y {}",
                        p.position.y
                    );
                }
                (got, want) => panic!("({px},{py}): rsplot {got:?} vs silx {want:?}"),
            }
        }
    }
}

#[test]
fn pick_height_map_vertex_within_one_pixel_like_silx() {
    // silx `_HeightMap._pickFull` tests the grid vertices in a 1 px square
    // (threshold 0 + 1); measured on a 3×4 height map at 200×200: hits for
    // offsets below 1 px, none beyond.
    let h: Vec<f32> = vec![0., 1., 2., 3., 1., 2., 3., 4., 2., 3., 4., 5.];
    let values: Vec<f64> = h.iter().map(|&v| f64::from(v)).collect();
    let mut item = HeightMapData::new();
    item.set_data(&h, 4, 3);
    item.set_colormapped_data(&values, 4, 3);
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 28);
    w.add_item(item);
    w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(3.0, 2.0, 5.0)));
    w.camera_mut().set_size((200.0, 200.0));
    w.set_viewpoint(CameraFace::Front);

    // Vertex (col 1, row 1, z 2) is data index 5.
    let (x, y) = ndc_of(&w, Vec3::new(1.0, 1.0, 2.0));
    let px = 0.01; // one pixel in NDC
    let pick = w.pick((x + 0.75 * px, y)).expect("0.75 px off picks");
    assert_eq!(pick.kind, ScenePickKind::Point { index: 5 });
    assert!(w.pick((x, y + 0.75 * px)).is_some());
    assert!(w.pick((x + 1.25 * px, y)).is_none(), "1.25 px off misses");
    assert!(w.pick((x, y + 1.25 * px)).is_none());
}

#[test]
fn pick_scatter2d_points_use_half_the_scatter3d_window() {
    // silx `Scatter2D._pickPoints` tests `|Δndc| < threshold / viewport`, with
    // no factor 2 (Scatter3D's `_pickFull` has it): size 12 → threshold 6 →
    // 3 px at 200×200 (1 px = 0.01 NDC). Measured on the same scene.
    let scatter = Scatter2D::new()
        .with_data(&[0.5, 0.3, 0.7], &[0.5, 0.3, 0.7], &[0.0, 1.0, 2.0])
        .with_size(12.0);
    let mut geo = Scene3dGeometry::new();
    scatter.append_to(&mut geo);
    let mut w = front_view_widget(29, geo);
    let (x, y) = ndc_of(&w, Vec3::new(0.5, 0.5, 0.0));
    assert!(w.pick((x + 0.025, y)).is_some(), "2.5 px off picks");
    assert!(w.pick((x + 0.035, y)).is_none(), "3.5 px off misses");
}

/// silx `pickItems` on a SOLID Scatter2D (5 points, 200×200): (px, py, picked
/// data index, x, y).
const SILX_SOLID_PICKS: &[(u32, u32, usize, f32, f32)] = &[
    (35, 50, 2, 0.331, 2.781),
    (50, 50, 2, 0.719, 2.781),
    (65, 50, 2, 1.107, 2.781),
    (80, 50, 2, 1.495, 2.781),
    (95, 50, 2, 1.884, 2.781),
    (110, 50, 3, 2.272, 2.781),
    (125, 50, 3, 2.660, 2.781),
    (140, 50, 3, 3.048, 2.781),
    (155, 50, 3, 3.436, 2.781),
    (170, 50, 3, 3.825, 2.781),
    (35, 65, 2, 0.331, 2.393),
    (50, 65, 2, 0.719, 2.393),
    (65, 65, 2, 1.107, 2.393),
    (80, 65, 2, 1.495, 2.393),
    (95, 65, 4, 1.884, 2.393),
    (110, 65, 4, 2.272, 2.393),
    (125, 65, 3, 2.660, 2.393),
    (140, 65, 3, 3.048, 2.393),
    (155, 65, 3, 3.436, 2.393),
    (170, 65, 3, 3.825, 2.393),
    (35, 80, 2, 0.331, 2.005),
    (50, 80, 2, 0.719, 2.005),
    (65, 80, 4, 1.107, 2.005),
    (80, 80, 4, 1.495, 2.005),
    (95, 80, 4, 1.884, 2.005),
    (110, 80, 4, 2.272, 2.005),
    (125, 80, 4, 2.660, 2.005),
    (140, 80, 4, 3.048, 2.005),
    (155, 80, 3, 3.436, 2.005),
    (170, 80, 3, 3.825, 2.005),
    (35, 95, 2, 0.331, 1.616),
    (50, 95, 4, 0.719, 1.616),
    (65, 95, 4, 1.107, 1.616),
    (80, 95, 4, 1.495, 1.616),
    (95, 95, 4, 1.884, 1.616),
    (110, 95, 4, 2.272, 1.616),
    (125, 95, 4, 2.660, 1.616),
    (140, 95, 4, 3.048, 1.616),
    (155, 95, 3, 3.436, 1.616),
    (170, 95, 3, 3.825, 1.616),
    (35, 110, 0, 0.331, 1.228),
    (50, 110, 0, 0.719, 1.228),
    (65, 110, 4, 1.107, 1.228),
    (80, 110, 4, 1.495, 1.228),
    (95, 110, 4, 1.884, 1.228),
    (110, 110, 4, 2.272, 1.228),
    (125, 110, 4, 2.660, 1.228),
    (140, 110, 4, 3.048, 1.228),
    (155, 110, 1, 3.436, 1.228),
    (170, 110, 1, 3.825, 1.228),
    (35, 125, 0, 0.331, 0.840),
    (50, 125, 0, 0.719, 0.840),
    (65, 125, 4, 1.107, 0.840),
    (80, 125, 4, 1.495, 0.840),
    (95, 125, 4, 1.884, 0.840),
    (110, 125, 4, 2.272, 0.840),
    (125, 125, 4, 2.660, 0.840),
    (140, 125, 1, 3.048, 0.840),
    (155, 125, 1, 3.436, 0.840),
    (170, 125, 1, 3.825, 0.840),
    (35, 140, 0, 0.331, 0.452),
    (50, 140, 0, 0.719, 0.452),
    (65, 140, 0, 1.107, 0.452),
    (80, 140, 0, 1.495, 0.452),
    (95, 140, 0, 1.884, 0.452),
    (110, 140, 1, 2.272, 0.452),
    (125, 140, 1, 2.660, 0.452),
    (140, 140, 1, 3.048, 0.452),
    (155, 140, 1, 3.436, 0.452),
    (170, 140, 1, 3.825, 0.452),
    (35, 155, 0, 0.331, 0.064),
    (50, 155, 0, 0.719, 0.064),
    (65, 155, 0, 1.107, 0.064),
    (80, 155, 0, 1.495, 0.064),
    (95, 155, 0, 1.884, 0.064),
    (110, 155, 1, 2.272, 0.064),
    (125, 155, 1, 2.660, 0.064),
    (140, 155, 1, 3.048, 0.064),
    (155, 155, 1, 3.436, 0.064),
    (170, 155, 1, 3.825, 0.064),
];

#[test]
fn pick_scatter2d_solid_returns_nearest_vertex_like_silx() {
    let scatter = Scatter2D::new()
        .with_data(
            &[0.0, 4.0, 0.0, 4.0, 2.0],
            &[0.0, 0.0, 3.0, 3.0, 1.5],
            &[1.0, 2.0, 3.0, 4.0, 5.0],
        )
        .with_visualization(Scatter2DVisualization::Solid);
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 28);
    w.add_item(scatter);
    w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 3.0, 0.0)));
    w.camera_mut().set_size((200.0, 200.0));
    w.set_viewpoint(CameraFace::Front);
    for py in (5..200).step_by(15) {
        for px in (5..200).step_by(15) {
            let ndc = (
                (px as f32 + 0.5) / 100.0 - 1.0,
                1.0 - (py as f32 + 0.5) / 100.0,
            );
            let want = SILX_SOLID_PICKS.iter().find(|h| h.0 == px && h.1 == py);
            match (w.pick(ndc), want) {
                (None, None) => {}
                (Some(p), Some(&(_, _, index, x, y))) => {
                    assert_eq!(p.kind, ScenePickKind::SolidVertex { index }, "({px},{py})");
                    assert!(
                        (p.position.x - x).abs() < 2e-3,
                        "({px},{py}) x {}",
                        p.position.x
                    );
                    assert!(
                        (p.position.y - y).abs() < 2e-3,
                        "({px},{py}) y {}",
                        p.position.y
                    );
                }
                (got, want) => panic!("({px},{py}): rsplot {got:?} vs silx {want:?}"),
            }
        }
    }
}

/// A triangle covering the box centre in the plane `z`.
fn tri_at(z: f32) -> GeometryItem {
    let mut geo = Scene3dGeometry::new();
    geo.add_triangle([0.0, 0.0, z], [1.0, 0.0, z], [0.5, 1.0, z], Color32::WHITE);
    GeometryItem::new(geo)
}

#[test]
fn pick_items_reports_each_hit_item_in_tree_order() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 40);
    let far = w.add_item(tri_at(0.2));
    let near = w.add_item(tri_at(0.8));
    let hidden = w.add_item(tri_at(0.5));
    w.tree_mut().set_visible(hidden, false);
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((200.0, 200.0));

    let hits = w.pick_items((0.0, 0.0));
    let ids: Vec<_> = hits.iter().map(|h| h.item).collect();
    // Tree order (silx `pickItems` traversal), hidden item absent, no sync needed.
    assert_eq!(ids, vec![far, near]);
    assert!((hits[0].pick.position.z - 0.2).abs() < 1e-3);
    assert!((hits[1].pick.position.z - 0.8).abs() < 1e-3);
}

#[test]
fn pick_items_applies_group_transform() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 41);
    let root = w.tree().root();
    let g = w.tree_mut().add_group(root).unwrap();
    let id = w.tree_mut().add(g, tri_at(0.5)).unwrap();
    w.tree_mut()
        .transform_mut(g)
        .unwrap()
        .set_translation(0.0, 0.0, 0.3);
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((200.0, 200.0));
    let hits = w.pick_items((0.0, 0.0));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item, id);
    assert!((hits[0].pick.position.z - 0.8).abs() < 1e-3);
}

#[test]
fn pick_is_gated_by_the_item_bounds_in_screen_space_like_silx() {
    // silx `Item3D._pickFastCheck`: an item is only tested when the click lies
    // inside the NDC box of its vertex bounds, so a point's own pick tolerance
    // does not reach outside the item's bounds.
    let mut geo = Scene3dGeometry::new();
    geo.add_point([0.2, 0.5, 0.5], Color32::WHITE, 15.0, PointMarker::Circle);
    geo.add_point([0.8, 0.5, 0.5], Color32::WHITE, 15.0, PointMarker::Circle);
    let mut w = front_view_widget(60, geo);
    let (x, y) = ndc_of(&w, Vec3::new(0.2, 0.5, 0.5));
    assert!(w.pick((x + 0.04, y)).is_some(), "inside the bounds");
    assert!(
        w.pick((x - 0.04, y)).is_none(),
        "4 px outside the bounds is within the tolerance but not the box"
    );
}

#[test]
fn pick_is_gated_by_the_group_bounds_too() {
    let mut w = front_view_widget(61, Scene3dGeometry::new());
    let root = w.tree().root();
    let g = w.tree_mut().add_group(root).unwrap();
    let mut geo = Scene3dGeometry::new();
    geo.add_point([0.2, 0.5, 0.5], Color32::WHITE, 15.0, PointMarker::Circle);
    geo.add_point([0.8, 0.5, 0.5], Color32::WHITE, 15.0, PointMarker::Circle);
    w.tree_mut().add(g, GeometryItem::new(geo)).unwrap();
    let (x, y) = ndc_of(&w, Vec3::new(0.2, 0.5, 0.5));
    assert!(w.pick((x + 0.04, y)).is_some());
    assert!(w.pick((x - 0.04, y)).is_none());
}

/// A front-view widget (camera 200×200) holding `items` is built by `add`.
fn empty_front_widget(id: u64) -> SceneWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, id);
    w.add_item(GeometryItem::new(Scene3dGeometry::new()));
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((200.0, 200.0));
    w
}

/// silx `PositionInfoWidget.pick`: Scatter3D hit → its value, label and scene
/// position.
#[test]
fn position_reading_of_a_scatter3d_point_carries_its_value() {
    let mut w = empty_front_widget(60);
    w.add_item(Scatter3D::new().with_data(&[0.5], &[0.5], &[0.5], &[7.0]));
    let r = w.pick_reading((0.0, 0.0)).expect("point under the centre");
    assert_eq!(r.item, "Scatter3D");
    assert_eq!(r.data, vec![7.0]);
    assert!((r.position.x - 0.5).abs() < 1e-5 && (r.position.y - 0.5).abs() < 1e-5);
}

/// silx `_Image._pickFull`: an RGBA image reports its pixel (4 values), a data
/// image its scalar.
#[test]
fn position_reading_of_images_carries_the_picked_pixel() {
    let mut w = empty_front_widget(61);
    w.add_item(rsplot::ImageRgba3D::new().with_data(
        &[Color32::from_rgba_unmultiplied(1, 2, 3, 255)],
        1,
        1,
    ));
    let r = w.pick_reading((0.0, 0.0)).expect("image under the centre");
    assert_eq!(r.item, "ImageRgba");
    assert_eq!(r.data, vec![1.0, 2.0, 3.0, 255.0]);

    let mut w = empty_front_widget(62);
    w.add_item(rsplot::ImageData3D::new().with_data(&[9.0], 1, 1));
    let r = w.pick_reading((0.0, 0.0)).expect("image under the centre");
    assert_eq!((r.item.as_str(), r.data), ("ImageData", vec![9.0]));
}

/// A height-map point reports the colormapped value of its pixel.
#[test]
fn position_reading_of_a_height_map_carries_the_pixel_value() {
    let mut w = empty_front_widget(63);
    let mut hm = HeightMapData::new();
    assert!(hm.set_data(&[0.5; 4], 2, 2));
    assert!(hm.set_colormapped_data(&[1.0, 2.0, 3.0, 4.0], 2, 2));
    w.add_item(hm);
    let r = w
        .pick_reading(ndc_of(&w, Vec3::new(1.0, 0.0, 0.5)))
        .expect("height-map point");
    assert_eq!(r.data, vec![2.0], "row 0, col 1");
}

/// silx `_SUPPORTED_ITEMS` omits the colormapped mesh: it is never read, even
/// under the click; a supported item stays readable.
#[test]
fn position_reading_skips_unsupported_item_kinds() {
    let mut w = empty_front_widget(64);
    w.add_item(rsplot::ColormapMesh3D::new().with_data(
        &[[0.0, 0.0, 0.5], [1.0, 0.0, 0.5], [0.5, 1.0, 0.5]],
        &[1.0, 2.0, 3.0],
        None,
        rsplot::MeshDrawMode::Triangles,
        None,
    ));
    assert!(w.pick((0.0, 0.0)).is_some(), "the mesh itself is hit");
    assert!(w.pick_reading((0.0, 0.0)).is_none());
}

/// silx keeps the closest result and lets a later one win a depth tie (`<=`).
#[test]
fn position_reading_prefers_the_later_item_on_a_depth_tie() {
    let mut w = empty_front_widget(65);
    w.add_item(rsplot::ImageData3D::new().with_data(&[1.0], 1, 1));
    w.add_item(rsplot::ImageRgba3D::new().with_data(&[Color32::WHITE], 1, 1));
    assert_eq!(w.pick_reading((0.0, 0.0)).unwrap().item, "ImageRgba");
}

/// A 3×3×3 complex field with `re = z` and `im = 1`, framed front-on: Real
/// projects to the z index, Absolute to sqrt(z² + 1).
fn complex_ramp_widget(id: u64) -> (SceneWidget, rsplot::ItemId) {
    let mut w = empty_front_widget(id);
    let re: Vec<f32> = (0..27).map(|i| (i / 9) as f32).collect();
    let field = w.add_item(rsplot::ComplexField3D::new().with_data(&re, &[1.0; 27], 3, 3, 3));
    w.frame_tree();
    w.set_viewpoint(CameraFace::Front);
    (w, field)
}

/// silx `ComplexIsosurface` keeps the parent's mode data: the value at the
/// rounded voxel of the hit.
#[test]
fn position_reading_of_a_complex_isosurface_carries_the_field_value() {
    use rsplot::{Colormap, ColormapName};
    let (mut w, field) = complex_ramp_widget(64);
    w.tree_mut()
        .set_complex_mode(field, rsplot::ComplexMode::Real);
    w.tree_mut()
        .add(
            field,
            rsplot::ComplexIsosurface::new(
                1.0,
                rsplot::ComplexMode::Absolute,
                Colormap::autoscale(ColormapName::Viridis),
                Color32::WHITE,
            ),
        )
        .unwrap();
    let r = w
        .pick_reading((0.0, 0.0))
        .expect("surface under the centre");
    assert_eq!(r.item, "ComplexIsosurface");
    assert_eq!(r.data, vec![1.0]);
}

/// silx `Mesh._pickFull`: the data of a hit is the position of the triangle
/// corner with the largest barycentric weight, through the vertex indices.
#[test]
fn position_reading_of_a_mesh_carries_the_nearest_vertex_position() {
    let mut w = empty_front_widget(66);
    // Vertex 3 is unused; the indexed triangle is (2, 0, 1).
    let pos = [
        [0.0, 0.0, 0.5],
        [1.0, 0.0, 0.5],
        [0.5, 1.0, 0.5],
        [9.0, 9.0, 9.0],
    ];
    w.add_item(rsplot::Mesh3D::new().with_data(
        &pos,
        rsplot::MeshColor::Uniform(Color32::WHITE),
        None,
        rsplot::MeshDrawMode::Triangles,
        Some(&[2, 0, 1]),
    ));
    let r = w
        .pick_reading(ndc_of(&w, Vec3::new(0.5, 0.9, 0.5)))
        .expect("triangle under the click");
    assert_eq!(r.data, vec![0.5, 1.0, 0.5], "vertex 2, the nearest corner");
}

/// silx `Box._pickFull`: the data of a hit is the centre of the picked box.
#[test]
fn position_reading_of_a_box_carries_its_centre() {
    let mut w = empty_front_widget(67);
    let mut b = rsplot::Box3D::new();
    assert!(b.set_data(
        [0.5, 0.5, 0.5],
        &[Color32::WHITE],
        &[[0.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        (0.0, [0.0, 0.0, 0.0]),
    ));
    w.add_item(b);
    // Frame both boxes: a click outside the viewport picks nothing.
    w.camera_mut()
        .reset_camera((Vec3::new(-0.5, -0.5, -0.5), Vec3::new(2.5, 0.5, 0.5)));
    let r = w
        .pick_reading(ndc_of(&w, Vec3::new(2.0, 0.0, 0.25)))
        .expect("second box under the click");
    assert_eq!(r.data, vec![2.0, 0.0, 0.0]);
}

/// silx `_Image._pickFull` works in the item frame, so a rotated image still
/// reports the pixel under the click.
#[test]
fn position_reading_of_a_rotated_image_carries_the_picked_pixel() {
    let mut w = empty_front_widget(68);
    let mut img = rsplot::ImageData3D::new()
        .with_data(&[10.0, 20.0, 30.0, 40.0], 2, 2)
        .with_scale([0.2, 0.2]);
    img.transform_mut()
        .set_rotation(90.0, Vec3::new(0.0, 0.0, 1.0));
    w.add_item(img);
    // Pixel (row 1, col 1) spans (0.2..0.4)² before the turn; its centre
    // (0.3, 0.3) goes to (-0.3, 0.3).
    let r = w
        .pick_reading(ndc_of(&w, Vec3::new(-0.3, 0.3, 0.0)))
        .expect("image under the click");
    assert_eq!(r.data, vec![40.0]);
}

/// silx `pickItems` walks `getItems()`, which lists isosurfaces in the order
/// they were added; the by-level order is only how they are drawn.
#[test]
fn pick_items_lists_isosurfaces_in_insertion_order() {
    let mut w = empty_front_widget(68);
    let ramp: Vec<f32> = (0..27).map(|i| (i / 9) as f32).collect();
    let field = w.add_item(rsplot::ScalarField3D::new().with_data(&ramp, 3, 3, 3));
    w.frame_tree();
    w.set_viewpoint(CameraFace::Front);
    let mut add = |level| {
        w.tree_mut()
            .add(field, rsplot::Isosurface::new(level, Color32::WHITE))
            .unwrap()
    };
    let (low, high) = (add(0.5), add(1.5));
    let order: Vec<_> = w
        .pick_items((0.0, 0.0))
        .into_iter()
        .map(|hit| hit.item)
        .filter(|id| [low, high].contains(id))
        .collect();
    assert_eq!(order, vec![low, high]);
}
