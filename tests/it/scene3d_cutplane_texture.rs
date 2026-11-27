//! The cut plane samples the volume per fragment like silx `ColormapMesh3D`
//! (`scene/cutplane.py`): a texture coordinate `position / size`, GL NEAREST or
//! GL_LINEAR with clamp-to-edge, then the colormap LUT. Expected bands come from
//! numpy replaying that formula on the same volume.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::{
    Camera, Colormap, ColormapName, CutPlane, ImageInterpolation, ScalarField3D, SceneTree, Vec3,
    install_scene3d, set_scene3d, snapshot_scene3d,
};

/// Four flat LUT bands of 64 entries: red, green, blue, white.
fn band_lut() -> Vec<[u8; 4]> {
    (0..256)
        .map(|i| match i / 64 {
            0 => [255, 0, 0, 255],
            1 => [0, 255, 0, 255],
            2 => [0, 0, 255, 255],
            _ => [255, 255, 255, 255],
        })
        .collect()
}

/// Band of a rendered pixel, `None` when it matches none of the four colours.
fn band_of(px: &[u8]) -> Option<usize> {
    let hi = |c: u8| c > 160;
    let lo = |c: u8| c < 90;
    match (hi(px[0]), hi(px[1]), hi(px[2])) {
        (true, false, false) if lo(px[1]) && lo(px[2]) => Some(0),
        (false, true, false) if lo(px[0]) && lo(px[2]) => Some(1),
        (false, false, true) if lo(px[0]) && lo(px[1]) => Some(2),
        (true, true, true) => Some(3),
        _ => None,
    }
}

/// One cut-plane scene: volume, plane, sampling and colormap.
struct Case<'a> {
    data: &'a [f32],
    dims: (usize, usize, usize),
    normal: Vec3,
    point: Vec3,
    interpolation: ImageInterpolation,
    colormap: Colormap,
    below_min: bool,
}

fn render(rs: &RenderState, case: Case, camera: &Camera, size: (u32, u32)) -> Vec<u8> {
    install_scene3d(rs);
    let mut tree = SceneTree::new();
    let (d, h, w) = case.dims;
    let field = tree.add_to_root(ScalarField3D::new().with_data(case.data, d, h, w));
    let cut = tree.children(field)[0];
    {
        let cp = tree.item_mut::<CutPlane>(cut).expect("cut plane child");
        cp.set_colormap(case.colormap);
        cp.set_normal(case.normal);
        cp.set_point(case.point);
        cp.set_interpolation(case.interpolation);
        cp.set_stroke_visible(false);
        cp.set_display_values_below_min(case.below_min);
    }
    tree.set_visible(cut, true);
    tree.sync_children();
    set_scene3d(rs, 0, &tree.geometry());
    snapshot_scene3d(rs, 0, camera, Color32::BLACK, size).expect("snapshot")
}

/// Pixel `(col, row)` of world point `p` in a `size` render through `camera`.
fn pixel_of(camera: &Camera, p: [f32; 3], size: (u32, u32)) -> (usize, usize) {
    let ndc = camera
        .matrix()
        .transform_point(Vec3::new(p[0], p[1], p[2]), true);
    let x = (ndc.x * 0.5 + 0.5) * size.0 as f32;
    let y = (0.5 - ndc.y * 0.5) * size.1 as f32;
    (x as usize, y as usize)
}

#[test]
fn a_volume_wider_than_256_keeps_every_voxel_with_nearest() {
    // x-parity stripes: value 0 on even columns, 1 on odd. A 256-texel bake of
    // the slice drops voxels; per-fragment sampling keeps all 600.
    let (d, h, w) = (2usize, 2usize, 600usize);
    let data: Vec<f32> = (0..d * h * w).map(|i| (i % w % 2) as f32).collect();
    let size = (1800u32, 60u32);
    let aspect = size.0 as f32 / size.1 as f32;
    let dist = 320.0 / (aspect * 15f32.to_radians().tan());
    let camera = Camera::new(
        30.0,
        0.1,
        1000.0,
        (size.0 as f32, size.1 as f32),
        Vec3::new(300.0, 1.0, 1.0 + dist),
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.0, 1.0, 0.0),
    );
    let cmap = Colormap::new(ColormapName::Gray, 0.0, 1.0).with_lut(band_lut());
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let rgba = render(
        &rs,
        Case {
            data: &data,
            dims: (d, h, w),
            normal: Vec3::new(0.0, 0.0, 1.0),
            point: Vec3::new(300.0, 1.0, 1.0),
            interpolation: ImageInterpolation::Nearest,
            colormap: cmap,
            below_min: true,
        },
        &camera,
        size,
    );
    // Each voxel is 3 px wide: sample every voxel centre.
    for voxel in 0..w {
        let (col, row) = pixel_of(&camera, [voxel as f32 + 0.5, 1.0, 1.0], size);
        let px = &rgba[(row * size.0 as usize + col) * 4..][..4];
        let want = if voxel % 2 == 0 { 0 } else { 3 };
        assert_eq!(
            band_of(px),
            Some(want),
            "voxel {voxel} at px {col} = {px:?}"
        );
    }
}

/// Numpy replay of silx's sampling on `v = (3x + 5y + 7z) % 61` over an 8³
/// volume, on the plane `x + y + z = 12`: world point, nearest band, linear band.
const OBLIQUE: [([f32; 3], usize, usize); 12] = [
    ([2.2381, 4.8164, 4.9455], 3, 2),
    ([5.5596, 4.0796, 2.3608], 3, 2),
    ([5.3717, 2.9343, 3.6940], 2, 3),
    ([5.2744, 4.2757, 2.4499], 3, 2),
    ([5.1778, 4.5127, 2.3095], 3, 2),
    ([2.4737, 4.7962, 4.7302], 3, 2),
    ([4.6055, 4.6500, 2.7445], 2, 3),
    ([2.9927, 5.0526, 3.9547], 3, 2),
    ([2.5065, 4.7027, 4.7907], 3, 2),
    ([5.2142, 4.1679, 2.6179], 3, 2),
    ([5.4304, 2.7072, 3.8624], 2, 3),
    ([4.3616, 4.8861, 2.7523], 2, 3),
];

fn oblique_bands(interpolation: ImageInterpolation) -> Vec<(Option<usize>, usize)> {
    let n = 8usize;
    let data: Vec<f32> = (0..n * n * n)
        .map(|i| {
            let (x, y, z) = (i % n, i / n % n, i / (n * n));
            ((3 * x + 5 * y + 7 * z) % 61) as f32
        })
        .collect();
    let size = (400u32, 400u32);
    let centre = Vec3::new(4.0, 4.0, 4.0);
    let toward = Vec3::new(1.0, 1.0, 1.0).normalized();
    let camera = Camera::new(
        30.0,
        0.1,
        200.0,
        (size.0 as f32, size.1 as f32),
        centre + toward * 20.0,
        Vec3::new(0.0, 0.0, 0.0) - toward,
        Vec3::new(0.0, 0.0, 1.0),
    );
    let cmap = Colormap::new(ColormapName::Gray, 0.0, 64.0).with_lut(band_lut());
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let rgba = render(
        &rs,
        Case {
            data: &data,
            dims: (n, n, n),
            normal: toward,
            point: centre,
            interpolation,
            colormap: cmap,
            below_min: true,
        },
        &camera,
        size,
    );
    OBLIQUE
        .iter()
        .map(|&(p, nearest, linear)| {
            let (col, row) = pixel_of(&camera, p, size);
            let px = &rgba[(row * size.0 as usize + col) * 4..][..4];
            let want = if interpolation == ImageInterpolation::Nearest {
                nearest
            } else {
                linear
            };
            (band_of(px), want)
        })
        .collect()
}

#[test]
fn an_oblique_plane_samples_the_volume_like_silx_nearest() {
    for (i, (got, want)) in oblique_bands(ImageInterpolation::Nearest)
        .into_iter()
        .enumerate()
    {
        assert_eq!(got, Some(want), "nearest sample {i}");
    }
}

#[test]
fn linear_matches_the_trilinear_formula() {
    for (i, (got, want)) in oblique_bands(ImageInterpolation::Linear)
        .into_iter()
        .enumerate()
    {
        assert_eq!(got, Some(want), "linear sample {i}");
    }
}

/// Face-on camera over a `w`×`h` z=1 slice of a `w`×`h`×2 volume, 100 px per voxel.
fn face_on(w: usize, h: usize) -> (Camera, (u32, u32)) {
    let size = (w as u32 * 100, h as u32 * 100);
    let aspect = size.0 as f32 / size.1 as f32;
    let dist = (h as f32 / 2.0) / (15f32.to_radians().tan());
    let _ = aspect;
    let camera = Camera::new(
        30.0,
        0.1,
        1000.0,
        (size.0 as f32, size.1 as f32),
        Vec3::new(w as f32 / 2.0, h as f32 / 2.0, 1.0 + dist),
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.0, 1.0, 0.0),
    );
    (camera, size)
}

fn pixel_at(rgba: &[u8], size: (u32, u32), col: usize, row: usize) -> [u8; 4] {
    let i = (row * size.0 as usize + col) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn below_min_samples_are_discarded_only_when_display_is_off() {
    // 2×1 slab, left voxel 0 (at vmin), right voxel 1; vmin 0.5.
    let (w, h) = (2usize, 2usize);
    let data: Vec<f32> = (0..w * h * 2).map(|i| (i % w) as f32).collect();
    let (camera, size) = face_on(w, h);
    let cmap = || Colormap::new(ColormapName::Gray, 0.5, 1.0).with_lut(band_lut());
    let run = |below_min| {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        render(
            &rs,
            Case {
                data: &data,
                dims: (2, h, w),
                normal: Vec3::new(0.0, 0.0, 1.0),
                point: Vec3::new(1.0, 1.0, 1.0),
                interpolation: ImageInterpolation::Nearest,
                colormap: cmap(),
                below_min,
            },
            &camera,
            size,
        )
    };
    let shown = run(true);
    assert_eq!(
        band_of(&pixel_at(&shown, size, 50, 100)),
        Some(0),
        "below-min drawn"
    );
    let hidden = run(false);
    assert_eq!(
        pixel_at(&hidden, size, 50, 100),
        [0, 0, 0, 255],
        "below-min discarded"
    );
    assert_eq!(
        band_of(&pixel_at(&hidden, size, 150, 100)),
        Some(3),
        "above-min kept"
    );
}

#[test]
fn nan_is_discarded_under_log_but_drawn_in_nancolor_when_below_min_is_shown() {
    use rsplot::Normalization;
    let (w, h) = (2usize, 2usize);
    let data = vec![f32::NAN; w * h * 2];
    let (camera, size) = face_on(w, h);
    let run = |below_min| {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        let cmap = Colormap::new(ColormapName::Gray, 1.0, 10.0)
            .with_normalization(Normalization::Log)
            .with_nan_color([255, 0, 0, 255]);
        render(
            &rs,
            Case {
                data: &data,
                dims: (2, h, w),
                normal: Vec3::new(0.0, 0.0, 1.0),
                point: Vec3::new(1.0, 1.0, 1.0),
                interpolation: ImageInterpolation::Nearest,
                colormap: cmap,
                below_min,
            },
            &camera,
            size,
        )
    };
    assert_eq!(band_of(&pixel_at(&run(true), size, 100, 100)), Some(0));
    assert_eq!(pixel_at(&run(false), size, 100, 100), [0, 0, 0, 255]);
}
