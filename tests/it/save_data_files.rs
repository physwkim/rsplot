//! `PlotWidget::save_to_path` writes curve data in every silx curve format and
//! the active image as npy / ascii / csv (silx `SaveAction._saveCurve` /
//! `_saveImage`, actions/io.py:342-540).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, CurveFormat, ImageTextFormat, PlotWidget, YAxis, encode_curve, encode_image_edf,
    encode_image_npy, encode_image_png, encode_image_text, encode_image_tiff,
};

const X: [f64; 3] = [1.0, 2.0, 3.0];
const Y: [f64; 3] = [10.0, 20.0, 30.0];
const IMG: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

fn plot(curve: bool, image: bool) -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.set_graph_x_label("xs");
    p.set_graph_y_label("ys", YAxis::Left);
    if curve {
        p.add_curve(&X, &Y, Color32::RED);
    }
    if image {
        p.add_image(3, 2, &IMG, Colormap::viridis(0.0, 6.0));
    }
    p
}

fn saved(p: &PlotWidget, name: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("rsplot-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    assert!(p.save_to_path(&path, (64, 64)).unwrap(), "{name} not saved");
    std::fs::read(&path).unwrap()
}

fn curve(format: CurveFormat) -> Vec<u8> {
    encode_curve(format, &X, &Y, "xs", "ys", None, None)
}

#[test]
fn curves_are_saved_in_every_silx_curve_format() {
    let p = plot(true, false);
    assert_eq!(saved(&p, "c.txt"), curve(CurveFormat::Txt));
    assert_eq!(saved(&p, "c.csv"), curve(CurveFormat::Csv(',')));
    assert_eq!(saved(&p, "c.dat"), curve(CurveFormat::Spec));
    assert_eq!(saved(&p, "c.npy"), curve(CurveFormat::Npy));
}

#[test]
fn an_image_is_saved_as_npy_ascii_and_csv() {
    let p = plot(false, true);
    assert_eq!(saved(&p, "i.npy"), encode_image_npy(&IMG, 3, 2));
    assert_eq!(
        saved(&p, "i.dat"),
        encode_image_text(ImageTextFormat::Ascii, &IMG, 3, 2).into_bytes()
    );
    assert_eq!(
        saved(&p, "i.csv"),
        encode_image_text(ImageTextFormat::CsvComma, &IMG, 3, 2).into_bytes()
    );
}

#[test]
fn a_curve_wins_over_an_image_for_a_shared_extension() {
    let p = plot(true, true);
    assert_eq!(saved(&p, "both.npy"), curve(CurveFormat::Npy));
}

#[test]
fn nothing_is_written_without_data() {
    let p = plot(false, false);
    let path = std::env::temp_dir().join("rsplot-save-none.npy");
    assert!(!p.save_to_path(&path, (64, 64)).unwrap());
    assert!(!path.exists());
}

#[test]
fn an_image_is_saved_as_nxdata_with_its_axes() {
    use rust_hdf5::H5File;
    let mut p = plot(false, true);
    p.set_graph_title("T");
    let dir = std::env::temp_dir().join(format!("rsplot-nx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for ext in ["h5", "nx5", "nxs", "hdf", "hdf5", "cxi"] {
        let path = dir.join(format!("i.{ext}"));
        let _ = std::fs::remove_file(&path);
        assert!(p.save_to_path(&path, (64, 64)).unwrap(), "{ext} not saved");
        let f = H5File::open(&path).unwrap();
        let g = f
            .root_group()
            .group("entry")
            .unwrap()
            .group("data0")
            .unwrap();
        assert_eq!(g.attr_string("signal").unwrap(), "image");
        let img = f.dataset("entry/data0/image").unwrap();
        assert_eq!(img.shape(), vec![2, 3]);
        assert_eq!(img.read_raw::<f32>().unwrap(), IMG);
        assert_eq!(
            img.attr("interpretation").unwrap().read_string().unwrap(),
            "image"
        );
        assert_eq!(
            f.dataset("entry/data0/x")
                .unwrap()
                .read_raw::<f64>()
                .unwrap(),
            [0.0, 1.0, 2.0]
        );
        assert_eq!(
            f.dataset("entry/data0/y")
                .unwrap()
                .read_raw::<f64>()
                .unwrap(),
            [0.0, 1.0]
        );
    }
}

#[test]
fn a_curve_is_saved_as_nxdata_with_its_errors() {
    use rsplot::{CurveSpec, ErrorBars};
    use rust_hdf5::H5File;
    let mut p = plot(false, false);
    p.set_graph_title("T");
    let mut c = CurveSpec::new(&X, &Y, Color32::RED);
    c.y_error = Some(ErrorBars::Symmetric(0.5));
    c.x_error = Some(ErrorBars::Asymmetric {
        lower: vec![0.1, 0.2, 0.3],
        upper: vec![0.4, 0.5, 0.6],
    });
    p.add_curve_spec(c);
    let dir = std::env::temp_dir().join(format!("rsplot-nxc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("c.h5");
    let _ = std::fs::remove_file(&path);
    assert!(p.save_to_path(&path, (64, 64)).unwrap());
    let f = H5File::open(&path).unwrap();
    let g = f
        .root_group()
        .group("entry")
        .unwrap()
        .group("data0")
        .unwrap();
    assert_eq!(g.attr_string("signal").unwrap(), "y");
    assert_eq!(g.attr_string("title").unwrap(), "T");
    let y = f.dataset("entry/data0/y").unwrap();
    assert_eq!(y.read_raw::<f64>().unwrap(), Y);
    assert_eq!(y.attr("long_name").unwrap().read_string().unwrap(), "ys");
    assert_eq!(
        f.dataset("entry/data0/x")
            .unwrap()
            .read_raw::<f64>()
            .unwrap(),
        X
    );
    assert_eq!(
        f.dataset("entry/data0/errors")
            .unwrap()
            .read_raw::<f64>()
            .unwrap(),
        [0.5; 3]
    );
    let xe = f.dataset("entry/data0/x_errors").unwrap();
    assert_eq!(xe.shape(), vec![2, 3]);
    assert_eq!(
        xe.read_raw::<f64>().unwrap(),
        [0.1, 0.2, 0.3, 0.4, 0.5, 0.6]
    );
}

#[test]
fn a_second_nxdata_save_appends_a_group_and_keeps_the_first() {
    use rust_hdf5::H5File;
    let p = plot(true, false);
    let dir = std::env::temp_dir().join(format!("rsplot-nx2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("c.h5");
    let _ = std::fs::remove_file(&path);
    assert!(p.save_to_path(&path, (64, 64)).unwrap());
    assert!(p.save_to_path(&path, (64, 64)).unwrap());
    let f = H5File::open(&path).unwrap();
    let entry = f.root_group().group("entry").unwrap();
    assert_eq!(entry.attr_string("default").unwrap(), "data0");
    for g in ["data0", "data1"] {
        let g = entry.group(g).unwrap();
        assert_eq!(g.attr_string("NX_class").unwrap(), "NXdata");
        assert_eq!(g.attr_string("signal").unwrap(), "y");
    }
}

#[test]
fn an_image_is_saved_as_edf_tiff_and_rgb_png() {
    let p = plot(false, true);
    let cm = Colormap::viridis(0.0, 6.0);
    let rgb: Vec<u8> = IMG
        .iter()
        .flat_map(|&v| {
            let c = cm.color_at(f64::from(v));
            [c[0], c[1], c[2], c[3]]
        })
        .collect();
    let dir = std::env::temp_dir().join(format!("rsplot-img-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str| {
        let path = dir.join(name);
        assert!(p.save_image_to_path(&path).unwrap(), "{name} not saved");
        std::fs::read(path).unwrap()
    };
    assert_eq!(write("i.edf"), encode_image_edf(&IMG, 3, 2));
    assert_eq!(write("i.tif"), encode_image_tiff(&IMG, 3, 2));
    assert_eq!(write("i.png"), encode_image_png(&rgb, 3, 2).unwrap());
    // save_to_path reaches the EDF image too; .png/.tif stay figure snapshots.
    let path = dir.join("via.edf");
    assert!(p.save_to_path(&path, (64, 64)).unwrap());
    assert_eq!(std::fs::read(path).unwrap(), encode_image_edf(&IMG, 3, 2));
}

#[test]
fn the_nxdata_writer_types_are_exported_from_the_crate_root() {
    let dir = std::env::temp_dir().join(format!("rsplot-nxroot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("root.h5");
    let _ = std::fs::remove_file(&path);
    let x = [1.0, 2.0];
    let axes = [rsplot::NxAxis {
        name: "x",
        data: &x,
        long_name: None,
        errors: None,
    }];
    let data = rsplot::NxData {
        signal_name: "y",
        signal: rsplot::NxArray::F64(&x),
        shape: &[2],
        signal_long_name: None,
        signal_errors: Some(rsplot::NxErrors::Symmetric(&x)),
        axes: &axes,
        title: None,
        interpretation: None,
    };
    assert_eq!(
        rsplot::save_nxdata(&path, "/entry", &data).unwrap(),
        "data0"
    );
}

/// silx `_saveImage` saves `plot.getActiveImage()` only; with none active it
/// warns "No image to be saved" and writes nothing.
#[test]
fn an_image_is_not_saved_when_none_is_active() {
    let mut p = plot(false, true);
    p.set_active_image(None);
    let path =
        std::env::temp_dir().join(format!("rsplot-save-noactive-{}.npy", std::process::id()));
    assert!(!p.save_to_path(&path, (64, 64)).unwrap());
    assert!(!path.exists());
}

/// silx `_getAxesLabels`: `item.getXLabel() or axis.getLabel()`, so an empty
/// curve label falls back to the axis label.
#[test]
fn an_empty_curve_label_falls_back_to_the_axis_label() {
    let mut p = plot(false, false);
    let h = p.add_curve(&X, &Y, Color32::RED);
    p.set_curve_x_label(h, "");
    assert_eq!(saved(&p, "empty-label.csv"), curve(CurveFormat::Csv(',')));
}

/// silx `_saveScatter` (io.py:550): signal `values` over axes `x`, `y`, the
/// axis labels as long names, the scatter's errors as `<axis>_errors` (a
/// scalar broadcast to the point count) and the plot title.
#[test]
fn a_scatter_is_saved_as_nxdata_with_its_errors() {
    use rsplot::{ErrorBars, ScatterView};
    use rust_hdf5::H5File;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    v.set_graph_x_label("xs");
    v.set_graph_y_label("ys", YAxis::Left);
    v.set_graph_title("T");
    v.set_data_with_errors(
        &[0.0, 1.0, 2.0],
        &[5.0, 6.0, 7.0],
        &[0.25, 0.5, 0.75],
        Colormap::viridis(0.0, 1.0),
        Some(ErrorBars::Symmetric(0.5)),
        Some(ErrorBars::PerPoint(vec![0.1, 0.2, 0.3])),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("rsplot-nxs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.h5");
    let _ = std::fs::remove_file(&path);
    assert!(v.save_to_path(&path, (64, 64)).unwrap());
    let f = H5File::open(&path).unwrap();
    let g = f
        .root_group()
        .group("entry")
        .unwrap()
        .group("data0")
        .unwrap();
    assert_eq!(g.attr_string("signal").unwrap(), "values");
    assert_eq!(g.attr_string("title").unwrap(), "T");
    let read = |name: &str| {
        f.dataset(&format!("entry/data0/{name}"))
            .unwrap()
            .read_raw::<f64>()
            .unwrap()
    };
    assert_eq!(read("values"), [0.25, 0.5, 0.75]);
    assert_eq!(read("x"), [0.0, 1.0, 2.0]);
    assert_eq!(read("y"), [5.0, 6.0, 7.0]);
    // silx broadcasts the scalar into numpy.ones(..., float32).
    let xe = f.dataset("entry/data0/x_errors").unwrap();
    assert_eq!(xe.read_raw::<f32>().unwrap(), [0.5f32; 3]);
    assert_eq!(read("y_errors"), [0.1, 0.2, 0.3]);
    let x = f.dataset("entry/data0/x").unwrap();
    assert_eq!(x.attr("long_name").unwrap().read_string().unwrap(), "xs");
}

fn out(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("rsplot-filter-{}-{name}", std::process::id()))
}

/// The chosen name filter, not the extension, picks the format (silx calls
/// the selected filter's function): three filters share `.csv`.
#[test]
fn a_curve_name_filter_picks_its_delimiter() {
    let p = plot(true, false);
    let path = out("semi.csv");
    assert!(
        p.save_with_filter(&path, "Curve as \";\"-separated CSV (*.csv)", (64, 64))
            .unwrap()
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        encode_curve(CurveFormat::Csv(';'), &X, &Y, "xs", "ys", None, None)
    );
    let tab = out("tab.csv");
    assert!(
        p.save_with_filter(&tab, "Curve as tab-separated CSV (*.csv)", (64, 64))
            .unwrap()
    );
    assert_eq!(
        std::fs::read(&tab).unwrap(),
        encode_curve(CurveFormat::Csv('\t'), &X, &Y, "xs", "ys", None, None)
    );
}

/// silx `_saveCurves`: every curve is one scan of one SpecFile.
#[test]
fn all_curves_as_specfile_writes_one_scan_per_curve() {
    let mut p = plot(true, false);
    p.add_curve(&X, &[1.0, 2.0, 3.0], Color32::BLUE);
    let path = out("all.dat");
    assert!(
        p.save_with_filter(&path, "All curves as SpecFile (*.dat)", (64, 64))
            .unwrap()
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("\n#S ").count(), 2);
    assert!(text.contains("#S 1 ys\n") && text.contains("#S 2 ys\n"));
    assert!(text.starts_with(&format!("#F {}\n", path.display())));
    assert!(text.contains("\n1  10\n2  20\n3  30\n"));
}

#[test]
fn all_curves_as_specfile_without_a_curve_writes_nothing() {
    let p = plot(false, false);
    let path = out("none.dat");
    let _ = std::fs::remove_file(&path);
    assert!(
        !p.save_with_filter(&path, "All curves as SpecFile (*.dat)", (64, 64))
            .unwrap()
    );
    assert!(!path.exists());
}

#[test]
fn an_image_name_filter_picks_its_delimiter() {
    use rsplot::ImageTextFormat;
    let p = plot(false, true);
    let path = out("img-tab.csv");
    assert!(
        p.save_with_filter(&path, "Image data as tab-separated CSV (*.csv)", (64, 64))
            .unwrap()
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        encode_image_text(ImageTextFormat::CsvTab, &IMG, 3, 2).into_bytes()
    );
}

#[test]
fn an_unknown_name_filter_saves_nothing() {
    let p = plot(true, false);
    let path = out("unknown.xyz");
    assert!(!p.save_with_filter(&path, "Nope (*.xyz)", (64, 64)).unwrap());
    assert!(!path.exists());
}
