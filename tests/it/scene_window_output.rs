//! `SceneWindow` output actions (silx `OutputToolBar`: copy, save, print of the
//! `grabGL` snapshot). The save dialog forces the extension of the chosen
//! filter (`plot3d/actions/io.py` `SaveAction`), PNG or JPEG. Also the
//! `PlotWidget` copy / save / print actions, which share the native shims.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, ImageSpec, PlotWidget, SaveError, SceneWindow, SnapshotFormat, VideoFormat,
};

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

/// Copy needs a system clipboard, absent on a headless machine: the snapshot
/// must still reach the clipboard call, so a failure may only be the clipboard's.
fn assert_copy_reached_the_clipboard(result: Result<impl Sized, SaveError>) {
    if let Err(e) = result {
        let msg = e.to_string();
        assert!(msg.contains("clipboard"), "snapshot step failed: {msg}");
    }
}

#[test]
fn scene_copy_snapshot_reaches_the_clipboard_call() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut window = SceneWindow::new(&rs, 65);
    assert_copy_reached_the_clipboard(window.copy_snapshot(&rs, (32, 24)));
}

#[test]
fn plot_copy_to_clipboard_reaches_the_clipboard_call() {
    let (plot, _harness) = drawn_plot(66);
    assert_copy_reached_the_clipboard(plot.borrow().copy_to_clipboard((32, 24)));
}

#[test]
fn print_to_an_unknown_printer_is_declined_without_a_temp_file() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let name = "rsplot-no-such-printer";
    let mut window = SceneWindow::new(&rs, 67);
    assert!(!window.print_snapshot(&rs, name, (32, 24)).unwrap());
    let plot = PlotWidget::new(&rs, 68);
    assert!(!plot.print_graph_to(name, (32, 24)).unwrap());
    let tmp = std::env::temp_dir();
    let pid = std::process::id();
    for f in [
        format!("rsplot-scene-print-{pid}.png"),
        format!("rsplot-print-{pid}.png"),
    ] {
        assert!(!tmp.join(&f).exists(), "{f} left behind");
    }
}

#[test]
fn plot_save_to_path_writes_a_png_of_the_requested_size_and_declines_unknown_extensions() {
    let (plot, _harness) = drawn_plot(69);
    let plot = plot.borrow();
    let dir = std::env::temp_dir().join(format!("rsplot-plot-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let png = dir.join("p.png");
    assert!(plot.save_to_path(&png, (64, 48)).unwrap());
    let (w, h, _) =
        rsplot::widget::actions::io::decode_png_to_rgba(&std::fs::read(&png).unwrap()).unwrap();
    assert_eq!((w, h), (64, 48));

    let other = dir.join("p.unknown");
    assert!(!plot.save_to_path(&other, (64, 48)).unwrap());
    assert!(!other.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A plot that has been drawn once, so the backend holds GPU data to read back.
fn drawn_plot(id: u64) -> (Rc<RefCell<PlotWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut widget = PlotWidget::new(&rs, id);
    widget.add_image_spec(ImageSpec::scalar(
        4,
        4,
        &[0.5f32; 16],
        Colormap::viridis(0.0, 1.0),
    ));
    let plot = Rc::new(RefCell::new(widget));
    let pc = plot.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(200.0, 150.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (plot, harness)
}

#[test]
fn video_format_forces_the_filter_extension_and_numbers_png_frames_like_silx() {
    use rsplot::widget::scene_video::png_series_path;
    assert_eq!(
        VideoFormat::Mng.apply_extension(Path::new("/tmp/v")),
        Path::new("/tmp/v.mng")
    );
    assert_eq!(
        VideoFormat::PngSeries.apply_extension(Path::new("v.PNG")),
        Path::new("v.PNG")
    );
    // silx: nbDigits = int(log10(nbFrames)) + 1, counter before the extension.
    assert_eq!(
        png_series_path(Path::new("v.png"), 7, 100),
        Path::new("v007.png")
    );
    assert_eq!(
        png_series_path(Path::new("v.png"), 3, 9),
        Path::new("v3.png")
    );
    assert_eq!(
        png_series_path(Path::new("v.png"), 12, 10),
        Path::new("v12.png")
    );
}

fn video_window(id: u64) -> (rsplot::egui_wgpu::RenderState, SceneWindow) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut window = SceneWindow::new(&rs, id);
    assert!(window.view_mut().set_data(&rs, &[1.0; 4 * 4 * 4], 4, 4, 4));
    (rs, window)
}

#[test]
fn save_video_writes_a_png_series_and_turns_the_scene_a_full_circle() {
    let (rs, mut window) = video_window(70);
    let before = window.view().scene().camera().extrinsic.position();
    let dir = std::env::temp_dir().join(format!("rsplot-video-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v.png");
    window
        .save_video(&rs, &path, VideoFormat::PngSeries, (16, 12), 4)
        .unwrap();
    assert!(!window.is_recording_video());
    let mut frames = Vec::new();
    for i in 0..4 {
        let file = dir.join(format!("v{i}.png"));
        let (w, h, rgba) =
            rsplot::widget::actions::io::decode_png_to_rgba(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!((w, h), (16, 12));
        frames.push(rgba);
    }
    assert_ne!(frames[0], frames[1], "the scene turns between frames");
    let after = window.view().scene().camera().extrinsic.position();
    assert!((after - before).length() < 1e-3, "{before:?} -> {after:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn save_video_writes_a_well_formed_mng_and_abort_deletes_it() {
    let (rs, mut window) = video_window(71);
    let dir = std::env::temp_dir().join(format!("rsplot-video-mng-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v.mng");
    window
        .save_video(&rs, &path, VideoFormat::Mng, (16, 12), 3)
        .unwrap();

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..8], b"\x8aMNG\r\n\x1a\n");
    let mut kinds = Vec::new();
    let mut at = 8;
    while at < bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind = std::str::from_utf8(&bytes[at + 4..at + 8])
            .unwrap()
            .to_owned();
        let body = &bytes[at + 8..at + 8 + len];
        if kind == "MHDR" {
            let f = |i: usize| u32::from_be_bytes(body[4 * i..4 * i + 4].try_into().unwrap());
            // width, height, ticks, layers, frames, play time, profile (silx mng.convert).
            assert_eq!(
                [f(0), f(1), f(2), f(3), f(4), f(5), f(6)],
                [16, 12, 25, 4, 3, 3, 1]
            );
        }
        kinds.push(kind);
        at += 12 + len;
    }
    assert_eq!(at, bytes.len());
    let mut want = vec!["MHDR"];
    want.extend(["IHDR", "IDAT", "IEND"].repeat(3));
    want.push("MEND");
    assert_eq!(kinds, want);

    // Each embedded image is a decodable 16x12 RGB PNG.
    let first_ihdr = 8 + 12 + 28;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let end = bytes[first_ihdr..]
        .windows(4)
        .position(|w| w == b"IEND")
        .unwrap()
        + first_ihdr
        + 8;
    png.extend_from_slice(&bytes[first_ihdr..end]);
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(
        (info.width, info.height, info.color_type),
        (16, 12, png::ColorType::Rgb)
    );

    window
        .start_video(&path, VideoFormat::Mng, (16, 12), 3)
        .unwrap();
    assert!(window.step_video(&rs).unwrap());
    window.abort_video();
    assert!(!path.exists(), "an aborted MNG is deleted");
    std::fs::remove_dir_all(&dir).unwrap();
}
