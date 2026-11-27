//! The save dialog's name filters come from the plot's `FileFilters` (silx
//! `SaveAction._actionTriggered`, io.py:661-690) and a chosen file is saved
//! through the registered function.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, FilterKind, PlotWidget, SaveFunc};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn names(p: &PlotWidget) -> Vec<String> {
    p.save_dialog_filters()
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

#[test]
fn registered_filters_are_offered_by_data_kind() {
    let mut p = plot();
    let noop: SaveFunc = Rc::new(|_, _| true);
    p.file_filters_mut().set_file_filter(
        FilterKind::All,
        "Mine (*.xyz)",
        noop.clone(),
        None,
        false,
    );
    p.file_filters_mut().set_file_filter(
        FilterKind::Image,
        "Mine image (*.img)",
        noop,
        None,
        false,
    );
    assert!(names(&p).contains(&"Mine (*.xyz)".to_owned()));
    // Image filters need an image (silx: `getActiveImage() is not None`).
    assert!(!names(&p).contains(&"Mine image (*.img)".to_owned()));

    let h = p.add_image(2, 2, &[0.0, 1.0, 2.0, 3.0], Colormap::viridis(0.0, 3.0));
    p.set_active_image(Some(h));
    assert!(names(&p).contains(&"Mine image (*.img)".to_owned()));
    let filters = p.save_dialog_filters();
    let (_, ext) = filters.iter().find(|(n, _)| n == "Mine (*.xyz)").unwrap();
    assert_eq!(ext, &["xyz".to_owned()]);
}

#[test]
fn a_chosen_path_is_saved_by_the_registered_function() {
    let mut p = plot();
    let calls: Rc<RefCell<Vec<(PathBuf, String)>>> = Rc::default();
    let log = calls.clone();
    let func: SaveFunc = Rc::new(move |path, filter| {
        log.borrow_mut().push((path.to_owned(), filter.to_owned()));
        true
    });
    p.file_filters_mut()
        .set_file_filter(FilterKind::All, "Mine (*.xyz)", func, None, false);

    assert!(p.save_chosen(&PathBuf::from("a.xyz"), (8, 8)).unwrap());
    assert_eq!(
        *calls.borrow(),
        [(PathBuf::from("a.xyz"), "Mine (*.xyz)".to_owned())]
    );

    // A path no registered filter claims keeps the built-in extension dispatch:
    // without a curve or image there is nothing to write.
    p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    assert!(!p.save_chosen(&PathBuf::from("a.unknown"), (8, 8)).unwrap());
    assert_eq!(calls.borrow().len(), 1);
}

#[test]
fn the_built_in_formats_are_file_filters_and_the_dialog_lists_exactly_those() {
    let p = plot();
    let from_filters = rsplot::FileFilters::default().dialog_filters(&[FilterKind::All]);
    assert!(
        from_filters
            .iter()
            .any(|(n, e)| n == "View Snapshot as PNG (*.png)" && e == &["png".to_owned()]),
        "{from_filters:?}"
    );
    // The data formats are silx's per-kind name filters, not built-ins.
    assert!(!from_filters.iter().any(|(n, _)| n.contains("NXdata")));
    // One source: a plot with no extra data offers what FileFilters offers.
    assert_eq!(p.save_dialog_filters(), from_filters);
}

#[test]
fn a_registered_filter_claims_an_extension_before_the_built_in_one() {
    let mut p = plot();
    let calls: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let log = calls.clone();
    let func: SaveFunc = Rc::new(move |path, _| {
        log.borrow_mut().push(path.to_owned());
        true
    });
    p.file_filters_mut()
        .set_file_filter(FilterKind::All, "Mine (*.csv)", func, None, false);
    assert!(p.save_chosen(&PathBuf::from("a.csv"), (8, 8)).unwrap());
    assert_eq!(*calls.borrow(), [PathBuf::from("a.csv")]);
}

#[test]
fn the_dialog_lists_silx_default_filters_per_data_kind() {
    let mut p = plot();
    assert!(!names(&p).iter().any(|n| n.starts_with("Curve as")));
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    p.set_active_curve(Some(c));
    let n = names(&p);
    let at = |name: &str| n.iter().position(|x| x == name).unwrap();
    assert!(at("Curve as Raw ASCII (*.txt)") < at("Curve as \";\"-separated CSV (*.csv)"));
    assert!(at("Curve as \";\"-separated CSV (*.csv)") < at("Curve as SpecFile (*.dat)"));
    assert!(n.contains(&"All curves as SpecFile (*.dat)".to_owned()));
    assert!(n.contains(&"Curve as NXdata (*.h5 *.nx5 *.nxs *.hdf *.hdf5 *.cxi)".to_owned()));
    assert!(
        !n.iter()
            .any(|x| x.starts_with("Image") || x.starts_with("Scatter"))
    );
}
