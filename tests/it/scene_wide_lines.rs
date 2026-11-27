//! 3D wide lines: GL line widths above one pixel are drawn as screen-space
//! quads (wgpu lines are always 1 px), so a width-`w` segment covers `w`
//! pixels across.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CameraFace, GeometryItem, Scene3dGeometry, SceneWidget};

const SIZE: u32 = 200;
const MAGENTA: Color32 = Color32::from_rgb(255, 0, 255);

fn is_magenta(p: &[u8]) -> bool {
    p[0] > 150 && p[2] > 150 && p[1] < 60
}

/// Magenta pixels in the vertical run through the image's middle column.
fn thickness_at_middle(rgba: &[u8]) -> usize {
    let x = SIZE as usize / 2;
    (0..SIZE as usize)
        .filter(|&y| is_magenta(&rgba[(y * SIZE as usize + x) * 4..][..4]))
        .count()
}

fn render(build: impl FnOnce(&mut Scene3dGeometry)) -> Vec<u8> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 70);
    let mut g = Scene3dGeometry::new();
    build(&mut g);
    w.add_item(GeometryItem::new(g));
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((SIZE as f32, SIZE as f32));
    w.snapshot(&rs, (SIZE, SIZE)).expect("snapshot")
}

#[test]
fn wide_line_covers_its_width_in_pixels() {
    for width in [2.0f32, 5.0, 8.0] {
        let rgba =
            render(|g| g.add_wide_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA, width, false));
        let n = thickness_at_middle(&rgba);
        assert!(
            (n as f32 - width).abs() <= 1.0,
            "width {width}: {n} px across"
        );
    }
}

#[test]
fn a_wide_line_is_not_thinner_than_a_plain_one() {
    let thin = thickness_at_middle(&render(|g| {
        g.add_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA);
    }));
    let wide = thickness_at_middle(&render(|g| {
        g.add_wide_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA, 4.0, false);
    }));
    assert!(thin <= 2, "plain line is {thin} px");
    assert!(wide >= thin + 2, "wide {wide} vs plain {thin}");
}

#[test]
fn a_diagonal_wide_line_is_width_pixels_along_the_minor_axis() {
    let rgba = render(|g| g.add_wide_line([0.0, 0.0, 0.5], [1.0, 1.0, 0.5], MAGENTA, 6.0, false));
    // GL widens along the minor axis: the vertical run of a 45 degree line is
    // `width`, not width * sqrt(2) (measured on NVIDIA, see scene3d_lines_gl).
    let n = thickness_at_middle(&rgba) as f32;
    assert!((n - 6.0).abs() <= 1.0, "{n} px");
}

/// Pixels differing between two snapshots, counted down the middle column.
fn changed_in_middle_column(a: &[u8], b: &[u8]) -> usize {
    let x = SIZE as usize / 2;
    (0..SIZE as usize)
        .filter(|&y| {
            let i = (y * SIZE as usize + x) * 4;
            a[i..i + 3] != b[i..i + 3]
        })
        .count()
}

#[test]
fn the_clip_plane_outline_is_two_pixels_wide() {
    use rsplot::{ClipPlane, Scatter3D, Vec3};
    let snap = |stroke: bool| {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        let mut w = SceneWidget::new(&rs, 70);
        w.add_item(Scatter3D::new().with_data(&[0.0, 1.0], &[0.0, 1.0], &[0.2, 0.8], &[0.0, 1.0]));
        let mut p = ClipPlane::new(Vec3::new(0.0, 0.0, 0.5), Vec3::new(0.0, 0.0, 1.0));
        p.set_stroke_visible(stroke);
        w.add_item(p);
        w.set_viewpoint(CameraFace::Top);
        w.camera_mut().set_size((SIZE as f32, SIZE as f32));
        w.snapshot(&rs, (SIZE, SIZE)).expect("snapshot")
    };
    let n = changed_in_middle_column(&snap(true), &snap(false));
    // Seen edge-on from the side the outline is a horizontal run; its
    // thickness across is 2 px, not the 1 px of a hardware line.
    assert!((2..=4).contains(&n), "{n} px changed");
}

/// Lengths of the magenta runs and of the gaps between them along the row
/// holding the most magenta, ignoring the runs that touch the image edge.
fn runs_and_gaps(rgba: &[u8]) -> (Vec<usize>, Vec<usize>) {
    let w = SIZE as usize;
    let row = (0..w)
        .max_by_key(|&y| {
            (0..w)
                .filter(|&x| is_magenta(&rgba[(y * w + x) * 4..][..4]))
                .count()
        })
        .unwrap();
    let lit: Vec<bool> = (0..w)
        .map(|x| is_magenta(&rgba[(row * w + x) * 4..][..4]))
        .collect();
    let (mut runs, mut gaps) = (Vec::new(), Vec::new());
    let mut start = 0;
    for x in 1..=w {
        if x == w || lit[x] != lit[start] {
            if start > 0 && x < w {
                if lit[start] { &mut runs } else { &mut gaps }.push(x - start);
            }
            start = x;
        }
    }
    (runs, gaps)
}

#[test]
fn a_dashed_line_keeps_its_dash_period_in_screen_pixels_at_any_zoom() {
    // silx `DashedLines`: 5 px on / 10 px off in screen space, whatever the
    // world length that the camera maps to the viewport.
    // A taller blue line in the scene changes the framing, hence the zoom.
    for length in [1.0f32, 3.0] {
        let rgba = render(|g| {
            g.add_dashed_line(
                [0.0, 0.5, 0.5],
                [1.0, 0.5, 0.5],
                MAGENTA,
                2.0,
                [5.0, 10.0],
                false,
            );
            g.add_line([0.0, 0.0, 0.5], [0.0, length, 0.5], Color32::BLUE);
        });
        let (runs, gaps) = runs_and_gaps(&rgba);
        assert!(runs.len() >= 3, "length {length}: runs {runs:?}");
        assert!(
            runs.iter().all(|&r| (4..=6).contains(&r)),
            "length {length}: runs {runs:?}"
        );
        assert!(
            gaps.iter().all(|&g| (9..=11).contains(&g)),
            "length {length}: gaps {gaps:?}"
        );
    }
}

/// Which columns of the row holding the most magenta are magenta.
fn lit_columns(rgba: &[u8]) -> Vec<bool> {
    let w = SIZE as usize;
    let lit = |x: usize, y: usize| is_magenta(&rgba[(y * w + x) * 4..][..4]);
    let row = (0..w)
        .max_by_key(|&y| (0..w).filter(|&x| lit(x, y)).count())
        .unwrap();
    (0..w).map(|x| lit(x, row)).collect()
}

#[test]
fn clipping_the_start_of_a_dashed_line_keeps_the_dash_phase() {
    // silx discards clipped fragments, so the dashes that remain sit where they
    // were; cutting the segment must not restart the pattern at the cut.
    use rsplot::Vec3;
    let dashed = |clip: bool| {
        lit_columns(&render(|g| {
            g.add_dashed_line(
                [0.0, 0.5, 0.5],
                [1.0, 0.5, 0.5],
                MAGENTA,
                2.0,
                [5.0, 10.0],
                false,
            );
            g.add_line([0.0, 0.0, 0.5], [0.0, 1.0, 0.5], Color32::BLUE);
            if clip {
                g.clip_to_half_space(Vec3::new(0.37, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0));
            }
        }))
    };
    let (whole, cut) = (dashed(false), dashed(true));
    let first_lit_in_cut = cut.iter().position(|&l| l).expect("part of the line stays");
    assert!(first_lit_in_cut > 40, "the cut removed the start");
    let from = first_lit_in_cut + 2;
    assert_eq!(whole[from..], cut[from..], "dash pattern moved");
}

/// silx `DashedLines` fragment shader (`primitives.py:590`): a fragment is
/// dropped when `mod(distance(origin + 0.5, fragCoord), on + off) > on`, where
/// `fragCoord` is the pixel centre and `origin` the line start in pixels.
fn silx_dash_lit(start_px: f32, x: usize, on: f32, off: f32) -> bool {
    let d = ((x as f32 + 0.5) - (start_px + 0.5)).abs();
    let period = on + off;
    d - period * (d / period).floor() <= on
}

#[test]
fn dash_pattern_matches_silx_fragment_rule() {
    use rsplot::Vec3;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 70);
    let mut g = Scene3dGeometry::new();
    g.add_dashed_line(
        [0.0, 0.5, 0.5],
        [1.0, 0.5, 0.5],
        MAGENTA,
        1.0,
        [5.0, 10.0],
        false,
    );
    g.add_line([0.0, 0.0, 0.5], [0.0, 1.0, 0.5], Color32::BLUE);
    w.add_item(GeometryItem::new(g));
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((SIZE as f32, SIZE as f32));
    let ndc = w
        .camera()
        .matrix()
        .transform_point(Vec3::new(0.0, 0.5, 0.5), true);
    let start_px = (ndc.x + 1.0) * 0.5 * SIZE as f32;
    let end = w
        .camera()
        .matrix()
        .transform_point(Vec3::new(1.0, 0.5, 0.5), true);
    let end_px = (end.x + 1.0) * 0.5 * SIZE as f32;
    let img = w.snapshot(&rs, (SIZE, SIZE)).expect("snapshot");
    // The scene chrome tints the row, so magenta is told from grey by r - g.
    let magenta = |x: usize| {
        let p = &img[(99 * SIZE as usize + x) * 4..][..4];
        p[0] as i32 - p[1] as i32 > 100
    };
    for x in (start_px.ceil() as usize + 2)..(end_px.floor() as usize - 2) {
        assert_eq!(
            magenta(x),
            silx_dash_lit(start_px, x, 5.0, 10.0),
            "column {x}, line {start_px}..{end_px}"
        );
    }
}
