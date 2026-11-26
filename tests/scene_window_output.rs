//! `SceneWindow` output actions (silx `OutputToolBar`: copy, save, print of the
//! `grabGL` snapshot). The save dialog forces the extension of the chosen
//! filter (`plot3d/actions/io.py` `SaveAction`), PNG or JPEG.

use std::path::Path;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{SceneWindow, SnapshotFormat};

#[test]
fn snapshot_format_forces_the_filter_extension_like_silx() {
    let png = SnapshotFormat::Png;
    let jpeg = SnapshotFormat::Jpeg;
    assert_eq!(
        png.apply_extension(Path::new("/tmp/a")),
        Path::new("/tmp/a.png")
    );
    assert_eq!(
        png.apply_extension(Path::new("/tmp/a.PNG")),
        Path::new("/tmp/a.PNG")
    );
    assert_eq!(
        png.apply_extension(Path::new("/tmp/a.jpg")),
        Path::new("/tmp/a.jpg.png")
    );
    assert_eq!(jpeg.apply_extension(Path::new("a")), Path::new("a.jpg"));
    // silx: a name no longer than the extension is always suffixed.
    assert_eq!(
        png.apply_extension(Path::new(".png")),
        Path::new(".png.png")
    );
}

#[test]
fn save_snapshot_writes_png_and_jpeg_of_the_requested_size() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut window = SceneWindow::new(&rs, 61);
    let dir = std::env::temp_dir().join(format!("rsplot-scene-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let png = dir.join("s.png");
    window
        .save_snapshot(&rs, &png, SnapshotFormat::Png, (64, 48))
        .unwrap();
    let (w, h, _) =
        rsplot::widget::actions::io::decode_png_to_rgba(&std::fs::read(&png).unwrap()).unwrap();
    assert_eq!((w, h), (64, 48));

    let jpg = dir.join("s.jpg");
    window
        .save_snapshot(&rs, &jpg, SnapshotFormat::Jpeg, (64, 48))
        .unwrap();
    assert_eq!(
        &std::fs::read(&jpg).unwrap()[..2],
        &[0xFF, 0xD8],
        "JFIF start of image"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
