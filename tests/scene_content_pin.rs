//! Pins what the item scenes draw: the geometry `SceneWidget` hands to the GPU
//! for fixed scenes covering every item type, as an FNV-1a digest of its debug
//! form. The scene-tree migration must leave every digest unchanged.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Box3D, ColormapMesh3D, ComplexField3D, Cylinder3D, HeightMapData, HeightMapRGBA, Hexagon3D,
    ImageData3D, ImageRgba3D, Mesh3D, MeshColor, MeshDrawMode, ScalarField3D, Scatter2D,
    Scatter2DVisualization, Scatter3D, Scene3dGeometry, SceneWidget, Vec3,
};

fn fnv(g: &Scene3dGeometry) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in format!("{g:?}").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    h
}

fn ramp(n: usize) -> Vec<f32> {
    (0..n).map(|i| ((i * 37) % 17) as f32 / 4.0).collect()
}

fn grid(w: usize, h: usize) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let (mut x, mut y, mut v) = (vec![], vec![], vec![]);
    for j in 0..h {
        for i in 0..w {
            x.push(i as f64 + 0.3 * (j % 2) as f64);
            y.push(j as f64);
            v.push(((i * 5 + j * 3) % 7) as f64);
        }
    }
    (x, y, v)
}

fn scatter_mesh(g: &mut Scene3dGeometry) {
    let n = 24;
    let x: Vec<f32> = (0..n).map(|i| (i as f32 * 0.4).cos()).collect();
    let y: Vec<f32> = (0..n).map(|i| (i as f32 * 0.4).sin()).collect();
    let z: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
    let v: Vec<f64> = (0..n).map(f64::from).collect();
    Scatter3D::new().with_data(&x, &y, &z, &v).append_to(g);
    let mut moved = Scatter3D::new().with_data(&x, &y, &z, &v);
    moved.transform_mut().set_translation(1.0, 2.0, 3.0);
    moved
        .transform_mut()
        .set_rotation(30.0, Vec3::new(0.0, 0.0, 1.0));
    moved.transform_mut().set_scale(2.0, 1.0, 0.5);
    moved.append_to(g);
    Mesh3D::new()
        .with_data(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.5]],
            MeshColor::Uniform(Color32::from_rgb(90, 170, 200)),
            None,
            MeshDrawMode::Triangles,
            None,
        )
        .append_to(g);
}

fn solids(g: &mut Scene3dGeometry) {
    let pos = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.3],
    ];
    ColormapMesh3D::new()
        .with_data(
            &pos,
            &[0.0, 1.0, 2.0, 3.0],
            None,
            MeshDrawMode::TriangleStrip,
            None,
        )
        .append_to(g);
    let mut b = Box3D::new();
    b.set_data(
        [1.0, 2.0, 3.0],
        &[Color32::RED],
        &[[5.0, 0.0, 0.0]],
        (0.0, [0.0, 0.0, 1.0]),
    );
    b.append_to(g);
    let mut c = Cylinder3D::new();
    c.set_data(
        1.0,
        2.0,
        &[Color32::GREEN],
        12,
        &[[0.0, 5.0, 0.0]],
        (20.0, [1.0, 0.0, 0.0]),
    );
    c.append_to(g);
    let mut h = Hexagon3D::new();
    h.set_data(
        1.0,
        1.0,
        &[Color32::BLUE],
        &[[0.0, 0.0, 5.0]],
        (0.0, [0.0, 0.0, 1.0]),
    );
    h.append_to(g);
}

fn images(g: &mut Scene3dGeometry) {
    let d: Vec<f64> = (0..12).map(f64::from).collect();
    ImageData3D::new().with_data(&d, 4, 3).append_to(g);
    let px: Vec<Color32> = (0..6u8)
        .map(|i| Color32::from_rgb(i * 40, 255 - i * 30, 7))
        .collect();
    ImageRgba3D::new()
        .with_data(&px, 3, 2)
        .with_origin([0.0, 0.0, 2.0])
        .append_to(g);
    HeightMapData::new().with_data(&ramp(12), 4, 3).append_to(g);
    HeightMapRGBA::new().with_data(&ramp(12), 4, 3).append_to(g);
}

fn scatter2d(g: &mut Scene3dGeometry) {
    let (x, y, v) = grid(4, 4);
    for vis in [
        Scatter2DVisualization::Points,
        Scatter2DVisualization::Lines,
        Scatter2DVisualization::Solid,
    ] {
        let mut s = Scatter2D::new().with_data(&x, &y, &v);
        s.set_visualization(vis);
        s.append_to(g);
    }
    let mut s = Scatter2D::new().with_data(&x, &y, &v);
    s.set_height_map(true);
    s.append_to(g);
}

fn volume(g: &mut Scene3dGeometry) {
    let mut f = ScalarField3D::new().with_data(&ramp(4 * 5 * 6), 4, 5, 6);
    f.add_isosurface(2.0, Color32::from_rgb(200, 30, 30));
    f.cut_plane_mut().set_visible(true);
    f.cut_plane_mut().set_point(Vec3::new(3.0, 2.0, 1.0));
    f.append_to(g);
    let n = 3 * 3 * 3;
    let re: Vec<f32> = ramp(n);
    let im: Vec<f32> = ramp(n).iter().rev().copied().collect();
    let mut c = ComplexField3D::new().with_data(&re, &im, 3, 3, 3);
    c.field_mut().cut_plane_mut().set_visible(true);
    c.append_to(g);
}

type Scene = (&'static str, fn(&mut Scene3dGeometry), u64);
const SCENES: [Scene; 5] = [
    ("scatter_mesh", scatter_mesh, 0x2c31fc2012ab0d03),
    ("solids", solids, 0xcbf6cca63ef34c74),
    ("images", images, 0xb0f44207975eaa10),
    ("scatter2d", scatter2d, 0x914e49cf70b07c93),
    ("volume", volume, 0xf5fb02bd64bbb552),
];

#[test]
fn scene_content_digests_are_unchanged() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    for (name, build, want) in SCENES {
        let mut g = Scene3dGeometry::new();
        build(&mut g);
        assert!(!g.is_empty(), "{name}");
        let mut w = SceneWidget::new(&rs, 7);
        w.set_geometry(&rs, g);
        assert_eq!(fnv(w.content()), want, "{name}: {:#018x}", fnv(w.content()));
    }
}
