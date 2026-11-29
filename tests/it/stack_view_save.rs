//! silx `StackView` registers an image save filter that writes the whole stack
//! (StackView.py:266-271,318-339). Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};
use rust_hdf5::H5File;

const FILTER: &str = "Stack of images as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)";

fn view() -> StackView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    StackView::new(&rs, 0)
}

#[test]
fn the_image_stack_filter_writes_the_loaded_volume() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data.clone(), [2, 3, 4], Colormap::viridis(0.0, 23.0))
        .unwrap();
    // The image item, which makes the image filters available.
    egui_kittest::Harness::new_ui(|ui| {
        v.show(ui);
    });
    assert!(v.save_dialog_filters().iter().any(|(n, _)| n == FILTER));

    let dir = std::env::temp_dir().join(format!("rsplot-stack-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("stack.h5");
    let _ = std::fs::remove_file(&path);
    assert!(v.save_with_filter(&path, FILTER, (100, 100)).unwrap());
    // silx `appendToFile=True`: a second save adds a group.
    assert!(v.save_with_filter(&path, FILTER, (100, 100)).unwrap());
    assert!(v.file_filters().appends_to_file(FILTER));

    let file = H5File::open(&path).unwrap();
    for group in ["data0", "data1"] {
        let ds = file.dataset(&format!("entry/{group}/image_stack")).unwrap();
        assert_eq!(ds.shape(), [2, 3, 4]);
        assert_eq!(ds.read_raw::<f32>().unwrap(), data);
    }
}
