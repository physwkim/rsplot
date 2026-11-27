//! Pins what the item scenes draw: the geometry `SceneWidget` hands to the GPU
//! for fixed scenes covering every item type, as an FNV-1a digest of its debug
//! form, without its pick-only channels. The scene-tree migration must leave every digest unchanged.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Box3D, ColormapMesh3D, ComplexField3D, CutPlane, Cylinder3D, HeightMapData, HeightMapRGBA,
    Hexagon3D, ImageData3D, ImageRgba3D, Isosurface, Mesh3D, MeshColor, MeshDrawMode,
    ScalarField3D, Scatter2D, Scatter2DVisualization, Scatter3D, Scene3dGeometry, SceneWidget,
    Vec3,
};

fn fnv(g: &Scene3dGeometry) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    // `wide_lines`, `slices`, their `dash` and a point's `clip` postdate the pins; an empty
    // channel, a solid dash and an unclipped point are not content.
    let text = format!("{g:?}")
        .replace(" wide_lines: [],", "")
        .replace(", dash: [0.0, 0.0], dash_t0: 0.0", "")
        .replace(" labels: [],", "")
        .replace(" slices: [],", "")
        .replace(", clip: [0.0, 0.0, 0.0, 1.0]", "");
    // Pick-only channels are not drawn geometry.
    let text = ["point_pick_px", "mesh_data_index", "line_pick_anchors"]
        .iter()
        .fold(text, |t, field| strip_field(&t, field));
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    h
}

/// Remove the `field: [...]` entry (any nesting) from a `Debug` struct dump.
fn strip_field(text: &str, field: &str) -> String {
    let key = format!(" {field}: [");
    let Some(start) = text.find(&key) else {
        return text.to_owned();
    };
    let mut depth = 0;
    let mut end = start + key.len() - 1;
    for (i, c) in text[end..].char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            end += i + 1;
            break;
        }
    }
    let rest = text[end..].strip_prefix(',').unwrap_or(&text[end..]);
    format!("{}{}", &text[..start], rest)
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

fn scatter_mesh(g: &mut SceneWidget) {
    let n = 24;
    let x: Vec<f32> = (0..n).map(|i| (i as f32 * 0.4).cos()).collect();
    let y: Vec<f32> = (0..n).map(|i| (i as f32 * 0.4).sin()).collect();
    let z: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
    let v: Vec<f64> = (0..n).map(f64::from).collect();
    g.add_item(Scatter3D::new().with_data(&x, &y, &z, &v));
    let mut moved = Scatter3D::new().with_data(&x, &y, &z, &v);
    moved.transform_mut().set_translation(1.0, 2.0, 3.0);
    moved
        .transform_mut()
        .set_rotation(30.0, Vec3::new(0.0, 0.0, 1.0));
    moved.transform_mut().set_scale(2.0, 1.0, 0.5);
    g.add_item(moved);
    g.add_item(Mesh3D::new().with_data(
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.5]],
        MeshColor::Uniform(Color32::from_rgb(90, 170, 200)),
        None,
        MeshDrawMode::Triangles,
        None,
    ));
}

fn solids(g: &mut SceneWidget) {
    let pos = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.3],
    ];
    g.add_item(ColormapMesh3D::new().with_data(
        &pos,
        &[0.0, 1.0, 2.0, 3.0],
        None,
        MeshDrawMode::TriangleStrip,
        None,
    ));
    let mut b = Box3D::new();
    b.set_data(
        [1.0, 2.0, 3.0],
        &[Color32::RED],
        &[[5.0, 0.0, 0.0]],
        (0.0, [0.0, 0.0, 1.0]),
    );
    g.add_item(b);
    let mut c = Cylinder3D::new();
    c.set_data(
        1.0,
        2.0,
        &[Color32::GREEN],
        12,
        &[[0.0, 5.0, 0.0]],
        (20.0, [1.0, 0.0, 0.0]),
    );
    g.add_item(c);
    let mut h = Hexagon3D::new();
    h.set_data(
        1.0,
        1.0,
        &[Color32::BLUE],
        &[[0.0, 0.0, 5.0]],
        (0.0, [0.0, 0.0, 1.0]),
    );
    g.add_item(h);
}

fn images(g: &mut SceneWidget) {
    let d: Vec<f64> = (0..12).map(f64::from).collect();
    g.add_item(ImageData3D::new().with_data(&d, 4, 3));
    let px: Vec<Color32> = (0..6u8)
        .map(|i| Color32::from_rgb(i * 40, 255 - i * 30, 7))
        .collect();
    g.add_item(
        ImageRgba3D::new()
            .with_data(&px, 3, 2)
            .with_origin([0.0, 0.0, 2.0]),
    );
    g.add_item(HeightMapData::new().with_data(&ramp(12), 4, 3));
    g.add_item(HeightMapRGBA::new().with_data(&ramp(12), 4, 3));
}

fn scatter2d(g: &mut SceneWidget) {
    let (x, y, v) = grid(4, 4);
    for vis in [
        Scatter2DVisualization::Points,
        Scatter2DVisualization::Lines,
        Scatter2DVisualization::Solid,
    ] {
        let mut s = Scatter2D::new().with_data(&x, &y, &v);
        s.set_visualization(vis);
        g.add_item(s);
    }
    let mut s = Scatter2D::new().with_data(&x, &y, &v);
    s.set_height_map(true);
    g.add_item(s);
}

fn volume(g: &mut SceneWidget) {
    let f = ScalarField3D::new().with_data(&ramp(4 * 5 * 6), 4, 5, 6);
    let id = g.add_item(f);
    g.tree_mut()
        .add(id, Isosurface::new(2.0, Color32::from_rgb(200, 30, 30)))
        .expect("iso-surface child");
    let cut = g.tree().children(id)[0];
    g.tree_mut().set_visible(cut, true);
    g.tree_mut()
        .item_mut::<CutPlane>(cut)
        .expect("cut plane child")
        .set_point(Vec3::new(3.0, 2.0, 1.0));
    let n = 3 * 3 * 3;
    let re: Vec<f32> = ramp(n);
    let im: Vec<f32> = ramp(n).iter().rev().copied().collect();
    let c = ComplexField3D::new().with_data(&re, &im, 3, 3, 3);
    let id = g.add_item(c);
    let cut = g.tree().children(id)[0];
    g.tree_mut().set_visible(cut, true);
}

type Scene = (&'static str, fn(&mut SceneWidget), u64);
const SCENES: [Scene; 5] = [
    ("scatter_mesh", scatter_mesh, 0x9086f1524fdf58ab),
    ("solids", solids, 0x0281a9b3b84dc605),
    ("images", images, 0x87469997218a42ab),
    ("scatter2d", scatter2d, 0x2237286dea799477),
    ("volume", volume, 0xc5c44c11c4d9d4af),
];

#[test]
fn scene_content_digests_are_unchanged() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    for (name, build, want) in SCENES {
        let mut w = SceneWidget::new(&rs, 7);
        build(&mut w);
        assert!(!w.content().is_empty(), "{name}");
        assert_eq!(fnv(w.content()), want, "{name}: {:#018x}", fnv(w.content()));
    }
}
